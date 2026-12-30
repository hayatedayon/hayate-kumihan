//! どの字体にも無い字の知らせと、`Engine::covers`。

use crate::book::{BookParts, ChapterPart};
use crate::{Engine, LayoutSettings, LayoutWarning, LayoutWarningKind};

/// テスト用の字体だけの組版エンジン。
fn engine() -> Engine {
    Engine::builder().system_fonts(false).build()
}

fn warnings(chapters: &[&str], vertical: bool) -> Vec<LayoutWarning> {
    let book = BookParts {
        chapters: chapters
            .iter()
            .enumerate()
            .map(|(i, body)| ChapterPart {
                href: format!("OEBPS/c{i}.xhtml"),
                xhtml: format!("<html><body>{body}</body></html>").into(),
                linear: true,
                ..Default::default()
            })
            .collect(),
        vertical,
        ..Default::default()
    }
    .into_book();
    engine()
        .session(book)
        .unwrap()
        .layout(&LayoutSettings::default())
        .unwrap()
        .warnings
        .into_iter()
        .filter(|w| w.kind == LayoutWarningKind::GlyphsMissing)
        .collect()
}

#[test]
fn one_notice_for_each_chapter_counts_the_characters_by_script() {
    for vertical in [false, true] {
        // テスト用の字体には、ハングルとアラビア文字が無い。
        let found = warnings(
            &[
                "<p>a한글한</p><p>한 عربي</p>",
                "<p>abc</p>",
                "<p><ruby>글<rt>글</rt></ruby></p>",
            ],
            vertical,
        );
        let chapters: Vec<_> = found.iter().map(|w| w.chapter_index).collect();
        assert_eq!(chapters, [Some(0), Some(2)], "{found:?}");
        assert_eq!(
            found[0].message,
            "chapter 0: no font has some of its characters \
             (number of different characters by script: Arabic: 4; Hangul: 2)"
        );
        assert!(found[1].message.ends_with("Hangul: 1)"), "{found:?}");
    }
}

#[test]
fn characters_that_need_no_glyph_are_not_reported() {
    let found = warnings(
        &["<p>a b\u{3000}c\u{200B}d\u{2060}e\u{FE0F}f&#xAD;g\tあ</p><pre>a\n\tb</pre>"],
        false,
    );
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn shaping_that_is_only_tried_is_not_reported() {
    // テスト用の字体には数学用の斜体の字が無く、数式は元の字で組む。
    let found = warnings(
        &["<p><math xmlns=\"http://www.w3.org/1998/Math/MathML\"><mi>a</mi></math></p>"],
        false,
    );
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn covers_asks_the_fonts_of_the_engine() {
    let mut engine = engine();
    assert!(engine.covers("abc あ \n\u{200D}\u{FE0F}"));
    assert!(!engine.covers("abc한"));
    assert!(!engine.covers("ก"));
    engine
        .load_user_font_bytes(include_bytes!("../tests/fonts/HayateTestIndic.ttf"))
        .unwrap();
    assert!(engine.covers("abc ก"));
    assert!(!engine.covers("ก한"));
}

#[test]
fn a_character_that_can_be_put_together_is_covered() {
    // 分解した字だけを持つ字体。
    let mut engine = Engine::builder().system_fonts(false).build();
    engine
        .load_user_font_bytes(include_bytes!("../tests/fonts/HayateTestDecomposed.ttf"))
        .unwrap();
    assert!(engine.covers("é"));
}
