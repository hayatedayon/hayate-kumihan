//! `Engine::set_hyphenation` と記録の鍵のテスト。

use crate::book::{ChapterPart, Inner};
use crate::display::DisplayItem;
use crate::{Engine, ErrorKind, HyphenationPatterns, LayoutSettings};

/// `kom-pli-ziert` を例外の語に持つ小さな型。
fn german() -> HyphenationPatterns {
    HyphenationPatterns::from_tex("", "kom-pli-ziert").unwrap()
}

fn engine() -> Engine {
    Engine::builder().system_fonts(false).build()
}

/// 本の言語 `lang` の本を狭い幅で組み、行末に足したハイフンの数。
fn hyphens(engine: &Engine, lang: &str, element_lang: &str) -> usize {
    hyphens_in(
        engine,
        lang,
        element_lang,
        "das ist sehr kompliziert kompliziert kompliziert",
    )
}

fn hyphens_in(engine: &Engine, lang: &str, element_lang: &str, text: &str) -> usize {
    let html = format!(
        r#"<html><body><p lang="{element_lang}" style="text-indent: 0; text-align: left">{text}</p></body></html>"#
    );
    let mut book = Inner {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: html.into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    book.metadata.language = Some(lang.to_string());
    let book = book.into_test_book();
    let mut count = 0;
    for width in (80..=220).step_by(4) {
        let settings = LayoutSettings {
            page_width: width as f32,
            page_height: 4000.0,
            margin: Some(0.0),
            font_size: 20.0,
            ..LayoutSettings::default()
        };
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        count += pages[0]
            .items
            .iter()
            .filter(|item| matches!(item, DisplayItem::Glyph(g) if g.annotation() && g.ch == '-'))
            .count();
    }
    count
}

#[test]
fn loaded_patterns_split_the_words_of_their_language() {
    let engine = engine();
    assert_eq!(hyphens(&engine, "de", "de"), 0);
    engine.set_hyphenation("de", german()).unwrap();
    assert!(hyphens(&engine, "de", "de") > 0);
    // 地域の付く言語は主言語の型を引き、本の言語でも要素の言語でも効く。
    assert!(hyphens(&engine, "de-AT", "de-CH") > 0);
    assert!(hyphens(&engine, "fr", "de") > 0);
    assert_eq!(hyphens(&engine, "de", "fr"), 0);
}

#[test]
fn patterns_for_a_region_are_not_used_for_the_bare_language() {
    let engine = engine();
    engine.set_hyphenation("de-CH", german()).unwrap();
    assert_eq!(hyphens(&engine, "de", "de"), 0);
    assert!(hyphens(&engine, "de", "de-CH") > 0);
}

#[test]
fn the_languages_and_the_environment_key_follow_the_loaded_patterns() {
    let engine = engine();
    let bundled: &[&str] = if cfg!(feature = "hyphenation-en") {
        &["en"]
    } else {
        &[]
    };
    assert_eq!(engine.hyphenation_languages(), bundled);
    let before = engine.layout_environment_key();

    engine.set_hyphenation("DE", german()).unwrap();
    let loaded = engine.layout_environment_key();
    assert_ne!(loaded, before);
    let mut expected = vec!["de"];
    expected.extend_from_slice(bundled);
    assert_eq!(engine.hyphenation_languages(), expected);

    // 同じ中身を載せ直しても鍵は変わらず、字数の下限か中身が違えば変わる。
    engine.set_hyphenation("de", german()).unwrap();
    assert_eq!(engine.layout_environment_key(), loaded);
    engine
        .set_hyphenation("de", german().with_min_chars(4, 4))
        .unwrap();
    assert_ne!(engine.layout_environment_key(), loaded);
    engine
        .set_hyphenation("de", HyphenationPatterns::from_tex("a1b", "").unwrap())
        .unwrap();
    assert_ne!(engine.layout_environment_key(), loaded);
}

#[test]
fn a_tag_without_a_language_or_of_a_cjk_language_is_refused() {
    let engine = engine();
    for tag in ["", " ", "und", "ja", "zh-Hant", "ko", "!!"] {
        let error = engine.set_hyphenation(tag, german()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{tag:?}");
    }
}

#[test]
fn at_most_64_languages_hold_patterns() {
    let engine = engine();
    for i in 0..64 {
        engine
            .set_hyphenation(&format!("aa-{i:03}"), german())
            .unwrap();
    }
    let error = engine.set_hyphenation("de", german()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::LimitExceeded);
    engine.set_hyphenation("aa-000", german()).unwrap();
}

#[test]
fn a_tag_is_read_as_its_language_and_region() {
    let engine = engine();
    for tag in ["DE_ch", "es-419", "sr-Latn-RS", "en-US"] {
        engine.set_hyphenation(tag, german()).unwrap();
    }
    assert_eq!(
        engine.hyphenation_languages(),
        ["de-ch", "en", "es-419", "sr-latn-rs"]
    );
}

/// どの語も分けない型。
fn nothing() -> HyphenationPatterns {
    HyphenationPatterns::from_tex("", "").unwrap()
}

#[test]
fn a_script_keeps_its_own_patterns() {
    let engine = engine();
    engine.set_hyphenation("de-Latn", german()).unwrap();
    engine.set_hyphenation("de-Cyrl", nothing()).unwrap();
    assert!(hyphens(&engine, "de-Latn", "de-Latn") > 0);
    assert_eq!(hyphens(&engine, "de-Cyrl", "de-Cyrl"), 0);
    // 文字体系の無い札は、文字体系の付いた型を引かない。
    assert_eq!(hyphens(&engine, "de", "de"), 0);
}

#[test]
fn patterns_are_looked_up_by_script_before_region() {
    let engine = engine();
    engine.set_hyphenation("de-AT", nothing()).unwrap();
    engine.set_hyphenation("de-Latn", german()).unwrap();
    assert!(hyphens(&engine, "de-Latn-AT", "de-Latn-AT") > 0);
    engine.set_hyphenation("de-Latn-AT", nothing()).unwrap();
    assert_eq!(hyphens(&engine, "de-Latn-AT", "de-Latn-AT"), 0);
}

#[test]
fn three_letter_and_older_tags_name_the_same_language() {
    for (loaded, book) in [("ger", "de"), ("de", "deu"), ("no", "nb"), ("nob", "no")] {
        let engine = engine();
        engine.set_hyphenation(loaded, german()).unwrap();
        assert!(hyphens(&engine, book, book) > 0, "{loaded} {book}");
    }
}

#[test]
fn the_parts_of_a_hyphenated_word_are_split_by_the_patterns() {
    let engine = engine();
    engine.set_hyphenation("de", german()).unwrap();
    let text = "xx-kompliziert xx-kompliziert xx-kompliziert";
    assert!(hyphens_in(&engine, "de", "de", text) > 0);
}

#[test]
fn removed_patterns_stop_splitting_words() {
    let engine = engine();
    let before = (
        engine.layout_environment_key(),
        engine.hyphenation_languages(),
    );
    engine.set_hyphenation("de", german()).unwrap();
    assert!(!engine.remove_hyphenation("de-CH"));
    assert!(!engine.remove_hyphenation("!!"));
    assert!(engine.remove_hyphenation("ger"));
    assert_eq!(hyphens(&engine, "de", "de"), 0);
    let after = (
        engine.layout_environment_key(),
        engine.hyphenation_languages(),
    );
    assert_eq!(after, before);
    assert!(!engine.remove_hyphenation("de"));
}

/// 狭い幅をいくつか試して、ハイフンで終わる行が続いた最大の数と、語を分けた行の合計を返す。
fn hyphen_runs(css: &str) -> (usize, usize) {
    let engine = engine();
    let word = "abc\u{ad}def\u{ad}ghi\u{ad}jkl\u{ad}mno ";
    let html = format!(
        r#"<html><body><p style="text-indent: 0; text-align: left; {css}">{}</p></body></html>"#,
        word.repeat(12)
    );
    let book = Inner {
        chapters: vec![ChapterPart {
            href: "OEBPS/c.xhtml".to_string(),
            xhtml: html.into(),
            linear: true,
            ..Default::default()
        }],
        ..Default::default()
    }
    .into_test_book();
    let (mut longest, mut total) = (0, 0);
    // どの幅にも 1 語は入る。
    for width in (200..=360).step_by(4) {
        let settings = LayoutSettings {
            page_width: width as f32,
            page_height: 4000.0,
            margin: Some(0.0),
            font_size: 20.0,
            ..LayoutSettings::default()
        };
        let pages = engine
            .session(book.clone())
            .unwrap()
            .layout(&settings)
            .unwrap()
            .pages;
        let mut lines = std::collections::BTreeMap::new();
        for item in &pages[0].items {
            if let DisplayItem::Glyph(g) = item {
                *lines.entry(g.y.round() as i32).or_insert(false) |= g.annotation() && g.ch == '-';
            }
        }
        let mut run = 0;
        for hyphenated in lines.into_values() {
            run = if hyphenated { run + 1 } else { 0 };
            longest = longest.max(run);
            total += usize::from(hyphenated);
        }
    }
    (longest, total)
}

#[test]
fn hyphenate_limit_lines_stops_successive_hyphens() {
    let (free, total) = hyphen_runs("");
    assert!(free > 2, "{free}");
    let (two, fewer) = hyphen_runs("hyphenate-limit-lines: 2");
    assert_eq!(two, 2);
    assert!(fewer < total);
    assert_eq!(hyphen_runs("hyphenate-limit-lines: 1").0, 1);
    assert_eq!(hyphen_runs("hyphenate-limit-lines: 0").0, 0);
    assert_eq!(
        hyphen_runs("hyphenate-limit-lines: no-limit"),
        (free, total)
    );
}
