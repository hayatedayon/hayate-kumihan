//! 前進幅の無い字形（母音記号など）を親の字に重ねて置くことのテスト。

use crate::book::{Book, Chapter};
use crate::display::{DisplayItem, GlyphPlacement};
use crate::{Engine, LayoutSettings};

const SERIF: &[u8] = include_bytes!("../tests/fonts/HayateTestSerif.ttf");
const HEBREW: &[u8] = include_bytes!("../tests/fonts/rtl/HayateTestHebrew.ttf");
const ARABIC: &[u8] = include_bytes!("../tests/fonts/rtl/HayateTestArabic.ttf");

/// 試験の字体だけで `body` を組み、1 ページ目の字と、その字形の画像を置く位置の左端と幅を返す。
fn placed(body: &str, width: f32) -> Vec<(GlyphPlacement, f32, f32)> {
    placed_with(SERIF, body, width)
}

/// `placed` を、欧文の字体を `serif` にして組む。
fn placed_with(serif: &[u8], body: &str, width: f32) -> Vec<(GlyphPlacement, f32, f32)> {
    let mut engine = Engine::builder()
        .system_fonts(false)
        .max_layout_threads(1)
        .build();
    let family = engine
        .load_user_font_bytes(serif)
        .unwrap()
        .families
        .remove(0);
    engine.load_user_font_bytes(HEBREW).unwrap();
    engine.load_user_font_bytes(ARABIC).unwrap();
    let book = Book {
        chapters: vec![Chapter {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>"),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    let settings = LayoutSettings {
        page_width: width,
        page_height: 400.0,
        margin: Some(20.0),
        font_size: 40.0,
        font_family: family,
        ..LayoutSettings::default()
    };
    let mut session = engine.session(book).unwrap();
    let pages = session.layout(&settings).unwrap().pages;
    pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => {
                let image = session.fonts().glyph_image(g, 1.0).ok().flatten()?;
                let left = g.image_position(&image).x;
                Some((g.clone(), left, image.width as f32))
            }
            _ => None,
        })
        .collect()
}

/// 前進幅の無い字形はどれも、直前の親の字の枠の中に画像の中心があり、親の字の範囲の終わりに長さ 0 で
/// 並ぶ。数を返す。
fn assert_marks_sit_on_their_bases(glyphs: &[(GlyphPlacement, f32, f32)]) -> usize {
    let mut marks = 0;
    let mut base: Option<&GlyphPlacement> = None;
    for (glyph, left, width) in glyphs {
        if glyph.role() != crate::display::GlyphRole::Base {
            continue;
        }
        if glyph.cell().width > 0.0 {
            base = Some(glyph);
            continue;
        }
        let base = base.expect("親の字がある");
        let (cell, center) = (base.cell(), left + width / 2.0);
        assert!(
            (cell.x - 2.0..=cell.x + cell.width + 2.0).contains(&center),
            "{:?}: {center} は {cell:?} の外",
            glyph.ch
        );
        assert_eq!(glyph.cell().y, cell.y, "記号は親の字と同じ行");
        assert_eq!(
            glyph.text_range().start,
            base.text_range().end,
            "{:?}",
            glyph.ch
        );
        assert_eq!(
            glyph.text_range().end,
            glyph.text_range().start,
            "{:?}",
            glyph.ch
        );
        marks += 1;
    }
    marks
}

const POINTED_HEBREW: &str = "\u{5e9}\u{5c1}\u{5b8}\u{5dc}\u{5b4}\u{5de}\u{5b7}";

const POINTED_ARABIC: &str = "\u{645}\u{64e}\u{62f}\u{64e}";

/// 左から右の行の中の、右から左の語。
#[test]
fn marks_are_drawn_on_their_base_letters() {
    for text in [POINTED_HEBREW, POINTED_ARABIC] {
        let glyphs = placed(&format!("<p>ab {text} cd</p>"), 600.0);
        assert!(assert_marks_sit_on_their_bases(&glyphs) >= 2, "{text:?}");
    }
}

/// 行の分け目、両端揃え、字間、圏点は、記号を親の字から離さない。
#[test]
fn marks_stay_with_their_base_letters_across_line_breaks_and_spacing() {
    let long = format!("ab {}", POINTED_HEBREW.repeat(12));
    for width in [90.0, 130.0, 170.0, 210.0] {
        for align in ["start", "justify"] {
            let body = format!("<p style=\"text-align: {align}\">{long}</p>");
            assert!(assert_marks_sit_on_their_bases(&placed(&body, width)) > 0);
        }
    }
    let spaced = format!("<p style=\"letter-spacing: 0.5em\">ab {POINTED_HEBREW}</p>");
    assert!(assert_marks_sit_on_their_bases(&placed(&spaced, 600.0)) >= 3);
    let emphasis = format!("<p style=\"text-emphasis: filled dot\">ab {POINTED_HEBREW}</p>");
    let glyphs = placed(&emphasis, 600.0);
    let dots = glyphs
        .iter()
        .filter(|(g, ..)| g.role() == crate::display::GlyphRole::Annotation)
        .count();
    let letters = glyphs
        .iter()
        .filter(|(g, ..)| g.role() == crate::display::GlyphRole::Base && g.cell().width > 0.0)
        .count();
    assert_eq!(dots, letters);
}

/// 試験の欧文の字体で、`zero` が真の字形の前進幅を 0 にする（`hmtx` は字形ごとに 4 バイト）。
fn serif_with_zero_advances(zero: impl Fn(usize) -> bool) -> Vec<u8> {
    let mut font = SERIF.to_vec();
    // 家族名を変え、ほかのテストの字体と取り違えないようにする（同じ長さの名前に書き換える）。
    let utf16 =
        |name: &str| -> Vec<u8> { name.encode_utf16().flat_map(u16::to_be_bytes).collect() };
    for (from, to) in [
        (b"HayateTestSerif".to_vec(), b"HayateZeroWidth".to_vec()),
        (utf16("HayateTestSerif"), utf16("HayateZeroWidth")),
    ] {
        let mut at = 0;
        while let Some(found) = font[at..].windows(from.len()).position(|w| w == from) {
            font[at + found..at + found + from.len()].copy_from_slice(&to);
            at += found + from.len();
        }
    }
    let tables = u16::from_be_bytes([font[4], font[5]]) as usize;
    let hmtx = (0..tables)
        .map(|i| 12 + 16 * i)
        .find(|&at| &font[at..at + 4] == b"hmtx")
        .expect("hmtx");
    let word = |at: usize| u32::from_be_bytes(font[at..at + 4].try_into().unwrap()) as usize;
    let (offset, length) = (word(hmtx + 8), word(hmtx + 12));
    for (gid, metric) in font[offset..offset + length]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .enumerate()
    {
        if zero(gid) {
            metric[..2].fill(0);
        }
    }
    font
}

/// 枠の幅が正の字の、枠の左端と幅。
fn cells(glyphs: &[(GlyphPlacement, f32, f32)]) -> Vec<(char, f32, f32)> {
    glyphs
        .iter()
        .map(|(g, ..)| (g.ch, g.cell().x, g.cell().width))
        .collect()
}

/// 前進幅の表が壊れた字体や、空白の幅が 0 の字体でも、記号でも書式の字でもない字は、字の大きさを空ける。
#[test]
fn letters_without_an_advance_in_the_font_still_take_their_room() {
    let broken = serif_with_zero_advances(|_| true);
    let found = cells(&placed_with(&broken, "<p>abc</p>", 600.0));
    assert_eq!(found.len(), 3);
    for pair in found.windows(2) {
        assert_eq!(pair[1].1 - pair[0].1, 40.0, "{found:?}");
    }
    // 字形の番号 1 は空白。
    let no_space = serif_with_zero_advances(|gid| gid == 1);
    let found = cells(&placed_with(&no_space, "<p>a b</p>", 600.0));
    let b = found.iter().find(|c| c.0 == 'b').expect("b");
    assert_eq!(b.1 - (found[0].1 + found[0].2), 40.0, "{found:?}");
}

/// ルビの読みの記号は親の字に重ね、読みの割り付けは前進幅のある字形だけで決める。
#[test]
fn marks_in_a_ruby_reading_sit_on_their_base_letters() {
    for mode in ["horizontal-tb", "vertical-rl"] {
        let ruby = |reading: &str| {
            let body = format!(
                "<p style=\"writing-mode: {mode}\"><ruby>abcdef<rt>{reading}</rt></ruby></p>"
            );
            placed(&body, 600.0)
                .into_iter()
                .filter(|(g, ..)| g.role() == crate::display::GlyphRole::Annotation)
                .collect::<Vec<_>>()
        };
        let pointed = ruby(POINTED_HEBREW);
        let plain = ruby("\u{5e9}\u{5dc}\u{5de}");
        let letters: Vec<_> = pointed
            .iter()
            .map(|(g, ..)| g.cell())
            .filter(|c| c.width > 0.0 && c.height > 0.0)
            .collect();
        let expected: Vec<_> = plain.iter().map(|(g, ..)| g.cell()).collect();
        assert_eq!(letters, expected, "{mode}: 記号は読みの場所を変えない");
        assert!(pointed.len() > letters.len(), "{mode}: 記号がある");
        let mut base = pointed[0].0.cell();
        for (mark, ..) in &pointed {
            let cell = mark.cell();
            if cell.width > 0.0 && cell.height > 0.0 {
                base = cell;
            } else if mode == "horizontal-tb" {
                assert_eq!((cell.x, cell.y), (base.x + base.width, base.y), "{mode}");
            } else {
                assert_eq!((cell.x, cell.y), (base.x, base.y + base.height), "{mode}");
            }
        }
    }
}

/// どの字体にも無い記号は、字の大きさを空けて、空けた場所に置く（前の字に寄せない）。
#[test]
fn a_mark_that_no_font_has_stays_in_its_own_room() {
    // 試験の字体には半濁点（U+309A）が無い。
    for mode in ["horizontal-tb", "vertical-rl"] {
        let body = format!("<p style=\"writing-mode: {mode}\">\u{304d}\u{309a}</p>");
        let glyphs = placed(&body, 600.0);
        assert_eq!(glyphs.len(), 2, "{mode}");
        let (mark, left, width) = &glyphs[1];
        let cell = mark.cell();
        assert!(cell.width > 0.0 && cell.height > 0.0, "{mode}");
        assert!(
            *left >= cell.x - 1.0 && left + width <= cell.x + cell.width + 1.0,
            "{mode}: {left} {width} {cell:?}"
        );
    }
}

/// 見えない書式の字（Default_Ignorable_Code_Point）のうち、かっこの向きを変えず、折り返せる所も
/// 作らないもの。
const UNSEEN: &str = "\u{200c}\u{200d}\u{200e}\u{202a}\u{202c}\u{202b}\u{202c}\u{202d}\u{202c}\u{202e}\u{202c}\u{2060}\u{2066}\u{2069}\u{2067}\u{2069}\u{2068}\u{2069}\u{feff}";

/// 右から左の向きを持つ見えない字。かっこの隣に置くとかっこの向きが変わるので、かなの間にだけ置く。
const UNSEEN_RIGHT_TO_LEFT: &str = "\u{61c}\u{200f}";

/// 見える字の、位置と枠。
fn visible(glyphs: &[(GlyphPlacement, f32, f32)]) -> Vec<(char, f32, f32, f32, f32)> {
    glyphs
        .iter()
        .filter(|(g, _, _)| !g.ch.is_whitespace() && g.cell().width > 0.0 && g.cell().height > 0.0)
        .map(|(g, left, _)| (g.ch, *left, g.cell().x, g.cell().y, g.cell().width))
        .collect()
}

/// 見えない字を混ぜても、字の位置と行の分け目は変わらない。
#[test]
fn format_characters_take_no_room() {
    let plain = "あいうえおかきくけこさしすせそ。「たちつてと」なに（ab）ぬね、cdの";
    let kana = |c: char| matches!(c, 'ぁ'..='ん');
    // 段落の頭は左から右の字（U+200E）にして、段落の向きを変えない。
    let mut mixed = format!("\u{200e}{UNSEEN}");
    let mut chars = plain.chars().peekable();
    while let Some(c) = chars.next() {
        mixed.push(c);
        mixed.push_str(UNSEEN);
        if kana(c) && chars.peek().copied().is_some_and(kana) {
            mixed.push_str(UNSEEN_RIGHT_TO_LEFT);
        }
    }
    for style in [
        "",
        "writing-mode: vertical-rl",
        "letter-spacing: 0.2em",
        "text-align: justify",
        "text-align: justify; text-justify: inter-character",
        "direction: rtl",
    ] {
        for width in [200.0, 240.0, 280.0, 600.0] {
            let body = |text: &str| format!("<p style=\"{style}\">{text}</p>");
            assert_eq!(
                visible(&placed(&body(&mixed), width)),
                visible(&placed(&body(plain), width)),
                "{style} {width}"
            );
        }
    }
}

/// 右から左の語の間と行の端の方向の制御も、場所を取らない。
#[test]
fn direction_marks_around_right_to_left_text_take_no_room() {
    // 字の並ぶ順を変えない所に置く。
    let plain = format!("ab {POINTED_HEBREW} cd {POINTED_ARABIC}");
    let mixed = format!(
        "\u{200e}ab \u{200f}{POINTED_HEBREW}\u{200f} cd \u{2067}{POINTED_ARABIC}\u{2069}\u{200e}"
    );
    for width in [180.0, 600.0] {
        assert_eq!(
            visible(&placed(&format!("<p>{mixed}</p>"), width)),
            visible(&placed(&format!("<p>{plain}</p>"), width)),
            "{width}"
        );
    }
}

/// U+200B は場所を取らず、そこで折り返せる。
#[test]
fn a_zero_width_space_takes_no_room_and_allows_a_break() {
    let wide = visible(&placed("<p>abcd\u{200b}efgh</p>", 600.0));
    assert_eq!(wide, visible(&placed("<p>abcdefgh</p>", 600.0)));
    let narrow = visible(&placed("<p>abcd\u{200b}efgh</p>", 180.0));
    let row = |c: char| narrow.iter().find(|g| g.0 == c).map(|g| g.3);
    assert_eq!(row('a'), row('d'));
    assert_eq!(row('e'), row('h'));
    assert!(row('d') < row('e'));
}
