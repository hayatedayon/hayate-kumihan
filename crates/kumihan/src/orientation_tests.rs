//! 縦組みで `text-orientation`（`mixed`・`upright`・`sideways`）が字の向きと並びに効くことのテスト。

use crate::book::{BookParts, ChapterPart};
use crate::display::{DisplayItem, GlyphPlacement};
use crate::{Engine, LayoutSettings};

/// `body` を縦組み（または横組み）で組み、1 ページ目の字を並びの順に返す。
fn glyphs(body: &str, css: &str, vertical: bool) -> Vec<GlyphPlacement> {
    let book = BookParts {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        vertical,
        css: css.to_string(),
        ..Default::default()
    }
    .into_book();
    let settings = LayoutSettings {
        page_width: 400.0,
        page_height: 400.0,
        margin: Some(40.0),
        font_size: 20.0,
        ..LayoutSettings::default()
    };
    let pages = Engine::new()
        .session(book)
        .unwrap()
        .layout(&settings)
        .unwrap()
        .pages;
    pages[0]
        .items
        .iter()
        .filter_map(|i| match i {
            DisplayItem::Glyph(g) => Some(g.clone()),
            _ => None,
        })
        .collect()
}

fn find(gs: &[GlyphPlacement], ch: char) -> &GlyphPlacement {
    gs.iter().find(|g| g.ch == ch).expect("字が組まれている")
}

const TEXT: &str = "<p>あA12b</p>";

#[test]
fn mixed_is_the_default() {
    for css in ["", "p { text-orientation: mixed }"] {
        let gs = glyphs(TEXT, css, true);
        assert!(!find(&gs, 'あ').rotate_cw(), "和文は立つ");
        assert!(find(&gs, 'A').rotate_cw(), "ラテン文字は横倒し");
        assert!(find(&gs, 'b').rotate_cw());
        // 2 桁の数字は縦中横で、同じ高さに横に並ぶ。
        assert!(!find(&gs, '1').rotate_cw());
        assert_eq!(find(&gs, '1').y, find(&gs, '2').y);
    }
}

#[test]
fn upright_stands_latin_and_digits_one_per_cell() {
    let gs = glyphs(TEXT, "p { text-orientation: upright }", true);
    for c in ['あ', 'A', '1', '2', 'b'] {
        assert!(!find(&gs, c).rotate_cw(), "{c} は立つ");
    }
    // 数字も縦中横にならず、1 字ずつ縦に並ぶ。
    assert!(find(&gs, '2').y > find(&gs, '1').y + 10.0);
    assert!(find(&gs, 'b').y > find(&gs, '2').y + 10.0);
    // どの字も同じ列の中央に並ぶ。
    let center = |g: &GlyphPlacement| g.x + g.cell_w / 2.0;
    assert!((center(find(&gs, 'A')) - center(find(&gs, 'あ'))).abs() < 1.0);
}

#[test]
fn sideways_lays_every_char_down() {
    let gs = glyphs(TEXT, "p { text-orientation: sideways }", true);
    for c in ['あ', 'A', '1', '2', 'b'] {
        assert!(find(&gs, c).rotate_cw(), "{c} は横倒し");
    }
    assert!(
        find(&gs, '2').y > find(&gs, '1').y + 5.0,
        "数字も縦中横にならない"
    );
}

#[test]
fn orientation_inherits_and_can_be_overridden() {
    let gs = glyphs(
        "<div><p>あA</p><p style=\"text-orientation: mixed\">いB</p></div>",
        "div { text-orientation: upright }",
        true,
    );
    assert!(!find(&gs, 'A').rotate_cw(), "親の upright を継ぐ");
    assert!(find(&gs, 'B').rotate_cw(), "子の mixed が勝つ");
}

#[test]
fn horizontal_text_ignores_orientation() {
    for value in ["upright", "sideways"] {
        let gs = glyphs(TEXT, &format!("p {{ text-orientation: {value} }}"), false);
        assert!(gs.iter().all(|g| !g.rotate_cw()), "{value}");
    }
}

#[test]
fn mixed_lays_every_rotated_script_down() {
    // UAX #50 で R の字（ASCII でないラテン・ギリシャ・キリルの字）は、ASCII と同じく横倒しになる。
    let gs = glyphs("<p>あCaféΑθήναЖ</p>", "", true);
    for c in ['C', 'é', 'Α', 'θ', 'ή', 'Ж'] {
        assert!(find(&gs, c).rotate_cw(), "{c} は横倒し");
    }
    assert!(!find(&gs, 'あ').rotate_cw());
}

#[test]
fn upright_stands_non_ascii_letters_one_per_cell() {
    let gs = glyphs("<p>éΑЖ</p>", "p { text-orientation: upright }", true);
    for c in ['é', 'Α', 'Ж'] {
        assert!(!find(&gs, c).rotate_cw(), "{c} は立つ");
    }
    assert!(
        find(&gs, 'Α').y > find(&gs, 'é').y + 10.0,
        "1 字ずつ縦に並ぶ"
    );
}
