//! 前進幅の無い字形（母音記号など）を親の字に重ねて置くことのテスト。

use crate::book::ChapterPart;
use crate::book::Inner;
use crate::display::{DisplayItem, GlyphPlacement};
use crate::{Engine, LayoutSettings, WritingMode};

const SERIF: &[u8] = include_bytes!("../tests/fonts/HayateTestSerif.ttf");
const OFFSETS: &[u8] = include_bytes!("../tests/fonts/HayateTestOffsets.ttf");
const DECOMPOSING: &[u8] = include_bytes!("../tests/fonts/HayateTestDecomposed.ttf");
const PRECOMPOSED: &[u8] = include_bytes!("../tests/fonts/HayateTestPrecomposed.ttf");
const HEBREW: &[u8] = include_bytes!("../tests/fonts/rtl/HayateTestHebrew.ttf");
const ARABIC: &[u8] = include_bytes!("../tests/fonts/rtl/HayateTestArabic.ttf");

/// 試験の字体だけで `body` を組み、1 ページ目の字と、その字形の画像を置く位置の左端と幅を返す。
fn placed(body: &str, width: f32) -> Vec<(GlyphPlacement, f32, f32)> {
    placed_with(SERIF, body, width)
}

/// `placed` を、欧文の字体を `serif` にして組む。
fn placed_with(serif: &[u8], body: &str, width: f32) -> Vec<(GlyphPlacement, f32, f32)> {
    placed_in(serif, body, width, None)
}

/// `placed_with` を、本全体の書字方向を `writing_mode` にして組む。
fn placed_in(
    serif: &[u8],
    body: &str,
    width: f32,
    writing_mode: Option<WritingMode>,
) -> Vec<(GlyphPlacement, f32, f32)> {
    drawn(serif, body, width, writing_mode)
        .into_iter()
        .map(|(g, image)| (g, image[0], image[2]))
        .collect()
}

/// `placed_in` と同じく組み、字と、その字形の画像を置く位置の左端と上端と幅を返す。
fn drawn(
    serif: &[u8],
    body: &str,
    width: f32,
    writing_mode: Option<WritingMode>,
) -> Vec<(GlyphPlacement, [f32; 3])> {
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
    let book = Inner {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    }
    .into_test_book();
    let settings = LayoutSettings {
        page_width: width,
        page_height: 400.0,
        margin: Some(20.0),
        font_size: 40.0,
        font_family: family,
        writing_mode,
        ..LayoutSettings::default()
    };
    let mut session = engine.session(book).unwrap();
    let pages = session.layout(&settings).unwrap().pages;
    pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Glyph(g) => {
                let image = session
                    .fonts()
                    .glyph_image(crate::Glyph::new(g), 1.0)
                    .ok()
                    .flatten()?;
                let at = g.image_position(&image);
                Some((g.clone(), [at.x, at.y, image.width as f32]))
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
            glyph.text_range().start(),
            base.text_range().end(),
            "{:?}",
            glyph.ch
        );
        assert_eq!(
            glyph.text_range().end(),
            glyph.text_range().start(),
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

/// 字体が字形をずらす機能（`halt`）を指定すると、親の字の画像は枠の中でずれ、重ねた記号も一緒にずれる。
/// 立てて組む縦組みの字には、横の行のずれを使わない。
#[test]
fn a_mark_moves_with_the_offset_of_its_base_letter() {
    for (mode, shift) in [("horizontal-tb", -20.0), ("vertical-rl", 0.0)] {
        // 画像の位置を、親の字の枠から測る。
        let lefts = |features: &str| {
            let body = format!(
                "<p style=\"writing-mode: {mode}; font-feature-settings: {features}\">\u{300c}\u{3099}</p>"
            );
            let glyphs = placed_with(OFFSETS, &body, 600.0);
            assert_eq!(glyphs.len(), 2, "{mode}");
            let cell = glyphs[0].0.cell();
            (glyphs[0].1 - cell.x, glyphs[1].1 - cell.x)
        };
        let (plain, halved) = (lefts("normal"), lefts("'halt'"));
        assert_eq!(halved.0 - plain.0, shift, "{mode}: 親の字");
        assert_eq!(halved.1 - plain.1, shift, "{mode}: 記号");
    }
}

/// 約物の詰めは、重ねた記号を組の相手に数えず、詰めた親の字の記号は元の位置のまま重なる。
#[test]
fn tightening_punctuation_keeps_marks_on_their_bases() {
    let relative = |text: &str| {
        let glyphs = placed_with(OFFSETS, &format!("<p>{text}</p>"), 600.0);
        let cell = glyphs[0].0.cell();
        (cell.width, glyphs[1].1 - glyphs[0].1)
    };
    let alone = relative("\u{300c}\u{3099}\u{3042}");
    let paired = relative("\u{300c}\u{3099}\u{300c}");
    assert_eq!((alone.0, paired.0), (40.0, 20.0));
    assert_eq!(alone.1, paired.1);
}

/// 合成済みの字が無い面は、字と記号に分けて組む。記号の位置を持たない面なら、合成済みの字を持つ後ろの
/// 面で組み、どの面にも無ければ分けたまま組む。
#[test]
fn a_decomposed_letter_takes_a_face_that_has_it_precomposed() {
    let glyphs = |fonts: &[&[u8]]| {
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        let family = engine
            .load_user_font_bytes(fonts[0])
            .unwrap()
            .families
            .remove(0);
        for font in &fonts[1..] {
            engine.load_user_font_bytes(font).unwrap();
        }
        let book = Inner {
            chapters: vec![ChapterPart {
                href: "OEBPS/c.xhtml".to_string(),
                xhtml: "<html><body><p>\u{e9}</p></body></html>".to_string().into(),
                linear: true,
                ..Default::default()
            }],
            ..Default::default()
        }
        .into_test_book();
        let settings = LayoutSettings {
            font_family: family,
            ..LayoutSettings::default()
        };
        let mut session = engine.session(book).unwrap();
        let pages = session.layout(&settings).unwrap().pages;
        pages[0]
            .items
            .iter()
            .filter(|item| matches!(item, DisplayItem::Glyph(_)))
            .count()
    };
    assert_eq!(glyphs(&[DECOMPOSING]), 2);
    assert_eq!(glyphs(&[DECOMPOSING, PRECOMPOSED]), 1);
}

/// 本の字体に太字が無く、字も無いときに字を 1 つずつ引き直しても、字間は 1 度だけ足す。
#[test]
fn letter_spacing_is_added_once_when_bold_letters_are_shaped_again() {
    let advances = |weight: &str| -> Vec<f32> {
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        let family = engine
            .load_user_font_bytes(SERIF)
            .unwrap()
            .families
            .remove(0);
        // 本の字体はヘブライ文字の字体で、太字を持たない。
        let css = "@font-face { font-family: emb; src: url(f.ttf) } p { font-family: emb }";
        let book = Inner {
            chapters: vec![ChapterPart {
                href: "OEBPS/c.xhtml".to_string(),
                xhtml: format!(
                    "<html><body><p style=\"font-weight: {weight}; letter-spacing: 10px\">abc\u{e01}</p></body></html>"
                ).into(),
                linear: true,
                ..Default::default()
            }],
            css: css.to_string(),
            css_files: vec![("OEBPS/c.css".to_string(), css.to_string())],
            fonts: [(
                "OEBPS/f.ttf".to_string(),
                std::sync::Arc::new(HEBREW.to_vec()),
            )]
            .into_iter()
            .collect(),
            ..Default::default()
        }.into_test_book();
        let settings = LayoutSettings {
            page_width: 600.0,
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
                DisplayItem::Glyph(g) => Some(g.cell().width),
                _ => None,
            })
            .collect()
    };
    // どの字体にも無いタイ文字があると、区間をまとめて本の字体で組み直せず、字を 1 つずつ引き直す。
    let regular = advances("400");
    assert_eq!(regular.len(), 4);
    assert_eq!(advances("700"), regular);
}

/// 字体の機能で全角より狭くなった約物は、重ねて詰めない。指定した機能を字体が持たず、全角のままなら、
/// ここで詰める。
#[test]
fn punctuation_narrowed_by_the_font_is_not_narrowed_again_in_a_layout() {
    let widths = |features: &str| -> Vec<f32> {
        let body = format!("<p style=\"font-feature-settings: {features}\">\u{300c}\u{300c}</p>");
        placed(&body, 600.0)
            .iter()
            .map(|(g, _, _)| g.cell().width)
            .collect()
    };
    // 試験の明朝は `halt` を持ち、`palt` を持たない。
    assert_eq!(widths("'halt'"), vec![20.0, 20.0]);
    assert_eq!(widths("'palt'"), vec![20.0, 40.0]);
}

/// 縦中横は横に組むので、字体が字形をずらす量がそのまま効く。
#[test]
fn combined_text_uses_the_offset_of_the_font() {
    let left = |features: &str| {
        let body = format!(
            "<p style=\"font-feature-settings: {features}\">\
             <span style=\"text-combine-upright: all\">\u{300c}</span></p>"
        );
        let glyphs = placed_in(OFFSETS, &body, 600.0, Some(WritingMode::Vertical));
        glyphs[0].1 - glyphs[0].0.cell().x
    };
    // 字形を左へ 20 ずらす（枠は狭めた送りの幅で、行の中央に置く）。
    assert_eq!(left("'halt'") - left("normal"), -20.0);
}

/// 右から左の字形の詰め（`kern`）は、詰める量を、後ろに並ぶ字形の送りと位置のずれで返す。
#[test]
fn a_right_to_left_glyph_is_drawn_with_its_kerning_offset() {
    let dalet = |features: &str| -> (f32, f32) {
        let body = format!("<p style=\"font-feature-settings: {features}\">אבגדה</p>");
        let glyphs = placed(&body, 600.0);
        let (g, left, _) = glyphs.iter().find(|g| g.0.ch == 'ד').expect("ד");
        (left - g.cell().x, g.cell().width)
    };
    let (kerned, plain) = (dalet("normal"), dalet("'kern' 0"));
    assert!(kerned.1 < plain.1, "{kerned:?} {plain:?}");
    // 画像の位置は 1/64 画素に丸まる。
    assert!(
        ((kerned.0 - plain.0) - (kerned.1 - plain.1)).abs() < 0.05,
        "{kerned:?} {plain:?}"
    );
}

/// 本の文が分解した形で書いてあっても、合成済みの字を持つ後ろの面で組む。
#[test]
fn a_letter_written_decomposed_takes_the_face_that_has_it_precomposed() {
    let widths = |text: &str| -> Vec<(char, crate::FontId, u16)> {
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        let family = engine
            .load_user_font_bytes(DECOMPOSING)
            .unwrap()
            .families
            .remove(0);
        engine.load_user_font_bytes(PRECOMPOSED).unwrap();
        let book = Inner {
            chapters: vec![ChapterPart {
                href: "OEBPS/c.xhtml".to_string(),
                xhtml: format!("<html><body><p>{text}</p></body></html>").into(),
                linear: true,
                ..Default::default()
            }],
            ..Default::default()
        }
        .into_test_book();
        let settings = LayoutSettings {
            font_family: family,
            ..LayoutSettings::default()
        };
        let mut session = engine.session(book).unwrap();
        let pages = session.layout(&settings).unwrap().pages;
        pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some((g.ch, g.font_id, g.glyph_id)),
                _ => None,
            })
            .collect()
    };
    let composed = widths("\u{e9}");
    let decomposed = widths("e\u{301}");
    assert_eq!(composed.len(), 1);
    assert_eq!(decomposed.len(), 1, "{decomposed:?}");
    assert_eq!(
        (composed[0].1, composed[0].2),
        (decomposed[0].1, decomposed[0].2)
    );
}

/// 縦の機能（`vhal`）は、縦組みの立てる字の送りと上下の位置を変え、重ねた記号は親の字と一緒に動く。
#[test]
fn vertical_features_move_upright_glyphs_and_their_marks() {
    let glyphs = |features: &str, mode: WritingMode| {
        let body = format!("<p style=\"font-feature-settings: {features}\">\u{3042}\u{3099}</p>");
        let glyphs = drawn(OFFSETS, &body, 600.0, Some(mode));
        assert_eq!(glyphs.len(), 2, "{features}");
        let cell = glyphs[0].0.cell();
        let at = |i: usize| (glyphs[i].1[0] - cell.x, glyphs[i].1[1] - cell.y);
        ((cell.width, cell.height), at(0), at(1))
    };
    let vertical = WritingMode::Vertical;
    let (plain, halved) = (glyphs("normal", vertical), glyphs("'vhal'", vertical));
    assert_eq!(halved.0, (plain.0 .0, plain.0 .1 / 2.0), "送りは半分");
    assert_eq!(
        halved.1,
        (plain.1 .0, plain.1 .1 - 20.0),
        "親の字は半角上へ"
    );
    assert_eq!(
        halved.2,
        (plain.2 .0, plain.2 .1 - 20.0),
        "記号も同じだけ上へ"
    );
    // 横組みには掛けない。
    let horizontal = WritingMode::Horizontal;
    assert_eq!(glyphs("'vhal'", horizontal), glyphs("normal", horizontal));
}

/// 横の送りを詰める機能は、縦の区間の縦の送りを変えない。
#[test]
fn horizontal_features_do_not_narrow_upright_glyphs() {
    let heights = |features: &str| -> Vec<f32> {
        let body = format!("<p style=\"font-feature-settings: {features}\">\u{300c}\u{3042}</p>");
        drawn(SERIF, &body, 600.0, Some(WritingMode::Vertical))
            .iter()
            .map(|(g, _)| g.cell().height)
            .collect()
    };
    assert_eq!(heights("'halt'"), heights("normal"));
}

/// 送りを丸ごと引く縦の機能の差は使わない（送り 0 の字は、前の字に付く記号になってしまう）。
#[test]
fn a_vertical_feature_that_removes_the_whole_advance_is_ignored() {
    let cells = |features: &str| -> Vec<(f32, f32)> {
        let body =
            format!("<p style=\"font-feature-settings: {features}\">\u{300c}\u{3042}\u{300c}</p>");
        drawn(OFFSETS, &body, 600.0, Some(WritingMode::Vertical))
            .iter()
            .map(|(g, _)| (g.cell().y, g.cell().height))
            .collect()
    };
    assert_eq!(cells("'vpal'"), cells("normal"));
}

/// 全部の字が横倒しになる区間は、横の詰めの機能が掛かる。立つ字が混ざる区間は掛けない。
#[test]
fn horizontal_features_narrow_sideways_runs_in_vertical_text() {
    let heights = |text: &str, features: &str| -> Vec<f32> {
        let body = format!("<p style=\"font-feature-settings: {features}\">{text}</p>");
        drawn(OFFSETS, &body, 600.0, Some(WritingMode::Vertical))
            .iter()
            .map(|(g, _)| g.cell().height)
            .collect()
    };
    assert!(heights("A", "'halt'")[0] < heights("A", "normal")[0]);
    assert_eq!(
        heights("\u{3042}A", "'halt'"),
        heights("\u{3042}A", "normal")
    );
}

/// 本の字体に太字が無く、字を 1 つずつ引き直した字にも、縦の機能の差を掛ける。
#[test]
fn vertical_features_apply_to_bold_letters_shaped_again() {
    let cells = |features: &str| -> Vec<f32> {
        let mut engine = Engine::builder()
            .system_fonts(false)
            .max_layout_threads(1)
            .build();
        let family = engine
            .load_user_font_bytes(SERIF)
            .unwrap()
            .families
            .remove(0);
        let css = "@font-face { font-family: emb; src: url(f.ttf) } p { font-family: emb }";
        let book = Inner {
            chapters: vec![ChapterPart {
                href: "OEBPS/c.xhtml".to_string(),
                // どの字体にも無いタイ文字があると、区間をまとめて組み直せず、字を 1 つずつ引き直す。
                xhtml: format!(
                    "<html><body><p style=\"font-weight: 700; font-feature-settings: {features}\">\u{3042}\u{e01}</p></body></html>"
                ).into(),
                linear: true,
                ..Default::default()
            }],
            css: css.to_string(),
            css_files: vec![("OEBPS/c.css".to_string(), css.to_string())],
            fonts: [(
                "OEBPS/f.ttf".to_string(),
                std::sync::Arc::new(OFFSETS.to_vec()),
            )]
            .into_iter()
            .collect(),
            ..Default::default()
        }.into_test_book();
        let settings = LayoutSettings {
            page_width: 600.0,
            page_height: 400.0,
            margin: Some(20.0),
            font_size: 40.0,
            font_family: family,
            writing_mode: Some(WritingMode::Vertical),
            ..LayoutSettings::default()
        };
        let mut session = engine.session(book).unwrap();
        let pages = session.layout(&settings).unwrap().pages;
        pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some(g.cell().height),
                _ => None,
            })
            .collect()
    };
    let (plain, halved) = (cells("normal"), cells("'vhal'"));
    assert_eq!(halved[0], plain[0] / 2.0, "{plain:?} {halved:?}");
}
