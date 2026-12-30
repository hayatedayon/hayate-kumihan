//! 欧文の字体（`latin_font_family`）と、本の字体の指定を使わない設定（`override_css_font_family`）。
//!
//! 欧文の字体にする `HayateTestHinted` は `A B C a b c 0-3` と少しのかなしか持たないので、ほかの字は
//! 設定の字体（`HayateTestSerif`）に進む。

use crate::book::Inner;
use std::sync::Arc;

use crate::book::{Book, ChapterPart};
use crate::display::DisplayItem;
use crate::font_order::Os;
use crate::{cache, Engine, FontAlias, LayoutSettings, WritingMode};

const SERIF: &[u8] = include_bytes!("../../tests/fonts/HayateTestSerif.ttf");
const HINTED: &[u8] = include_bytes!("../../tests/fonts/HayateTestHinted.ttf");
const BOOK: &str = "book";

fn book(css: &str, body: &str) -> Book {
    Inner {
        chapters: vec![ChapterPart {
            href: "c.xhtml".into(),
            xhtml: format!("<html><body>{body}</body></html>").into(),
            linear: true,
            ..Default::default()
        }],
        css_files: vec![("style.css".to_string(), css.to_string())],
        css: css.to_string(),
        ..Default::default()
    }
    .into_test_book()
}

fn engine() -> Engine {
    let mut engine = Engine::builder().system_fonts(false).build();
    engine.load_user_font_bytes(SERIF).unwrap();
    engine.load_user_font_bytes(HINTED).unwrap();
    engine
}

fn settings() -> LayoutSettings {
    LayoutSettings {
        font_family: "HayateTestSerif".into(),
        ..LayoutSettings::default()
    }
}

fn latin() -> LayoutSettings {
    LayoutSettings {
        latin_font_family: Some("HayateTestHinted".into()),
        ..settings()
    }
}

/// 組んだ字の順の、(字, 字体)。本の字体は `BOOK`。
fn faces(book: Book, settings: &LayoutSettings) -> Vec<(char, String)> {
    let engine = engine();
    let mut session = engine.session(book).unwrap();
    let pages = session.layout_chapter(0, settings).unwrap().pages;
    let state = engine.fonts().lock();
    pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|item| match item {
            DisplayItem::Glyph(glyph) => {
                let family = &state.system.db().face(glyph.font_id.0)?.families[0].0;
                let family = if family.starts_with(crate::fonts::BOOK_FAMILY_PREFIX) {
                    BOOK.to_string()
                } else {
                    family.clone()
                };
                Some((glyph.source_char(), family))
            }
            _ => None,
        })
        .filter(|(c, _)| !c.is_whitespace())
        .collect()
}

/// `H` の字は欧文の字体、ほかは設定の字体であること。
fn assert_latin(found: &[(char, String)], hinted: &str) {
    assert!(!found.is_empty());
    for (c, family) in found {
        let want = if hinted.contains(*c) {
            "HayateTestHinted"
        } else {
            "HayateTestSerif"
        };
        assert_eq!(family, want, "{c:?} in {found:?}");
    }
}

#[test]
fn latin_letters_and_digits_take_the_latin_font_where_the_setting_font_is_in_use() {
    let body = "<p>abc あい 012 def Ａ</p>";
    for css in ["", "p { font-family: serif }"] {
        assert_latin(&faces(book(css, body), &latin()), "abc012");
    }
    assert_latin(&faces(book("", body), &settings()), "");
}

#[test]
fn a_family_the_book_names_and_monospace_keep_their_own_fonts() {
    let body = "<p>abc あ</p>";
    let named = book("p { font-family: HayateTestSerif }", body);
    assert_latin(&faces(named, &latin()), "");
    let named = book("p { font-family: monospace }", body);
    let found = faces(named, &latin());
    assert!(
        found.iter().any(|(_, family)| family == "HayateTestSerif"),
        "{found:?}"
    );
}

#[test]
fn vertical_text_and_combined_digits_use_the_latin_font() {
    let mut vertical = latin();
    vertical.writing_mode = Some(WritingMode::Vertical);
    let css = ".t { text-combine-upright: all }";
    let body = "<p>あ abc <span class=\"t\">12</span> い<ruby>あ<rt>abc</rt></ruby></p>";
    let found = faces(book(css, body), &vertical);
    assert!(
        found.iter().filter(|(c, _)| *c == 'a').count() >= 1,
        "{found:?}"
    );
    assert_latin(&found, "abc12");
}

#[test]
fn override_replaces_the_families_of_the_book() {
    let css =
        "p { font-family: HayateTestHinted } code { font-family: HayateTestHinted, monospace }";
    let body = "<p>abc def</p>";
    let kept = faces(book(css, body), &settings());
    assert_eq!(kept[0].1, "HayateTestHinted", "{kept:?}");
    let mut over = settings();
    over.override_css_font_family = true;
    assert_latin(&faces(book(css, body), &over), "");

    // 欧文の字体は、置き換えた所にも効く。
    over.latin_font_family = Some("HayateTestHinted".into());
    assert_latin(&faces(book(css, body), &over), "abc");

    // 等幅を頼む並びは等幅のままで、欧文の字体にしない。
    let code = book(css, "<p><code>abc</code></p>");
    let found = faces(code, &over);
    assert!(
        found.iter().any(|(_, family)| family != "HayateTestHinted"),
        "{found:?}"
    );
}

#[test]
fn override_keeps_the_book_font_for_characters_the_setting_font_lacks() {
    // 本の字体は `HayateTestSerif`、設定の字体はそれより字の少ない `HayateTestHinted`。
    let embedded = |body: &str| {
        let css = "@font-face { font-family: Emb; src: url(f.ttf) } p { font-family: Emb }";
        let mut book = book(css, body);
        book.fonts
            .insert("f.ttf".to_string(), Arc::new(SERIF.to_vec()));
        book
    };
    let over = LayoutSettings {
        font_family: "HayateTestHinted".into(),
        override_css_font_family: true,
        ..LayoutSettings::default()
    };
    let found = faces(embedded("<p>abdあ漢</p>"), &over);
    let families: Vec<(char, &str)> = found.iter().map(|(c, f)| (*c, f.as_str())).collect();
    assert_eq!(
        families,
        [
            ('a', "HayateTestHinted"),
            ('b', "HayateTestHinted"),
            ('d', BOOK),
            ('あ', "HayateTestHinted"),
            ('漢', BOOK),
        ]
    );
}

#[test]
fn the_font_settings_are_part_of_the_key_and_bounded() {
    let settings = LayoutSettings::default();
    let key = cache::settings_cache_key(&settings);
    let mut over = settings.clone();
    over.override_css_font_family = true;
    assert_ne!(cache::settings_cache_key(&over), key);
    let mut named = settings.clone();
    named.latin_font_family = Some(String::new());
    assert_eq!(cache::settings_cache_key(&named), key);
    named.latin_font_family = Some("A".into());
    assert_ne!(cache::settings_cache_key(&named), key);
    named.latin_font_family = Some("a".repeat(1025));
    let error = named.validate().unwrap_err();
    assert!(error.to_string().contains("latin_font_family"), "{error}");
}

const QUOTE_NONE: &[u8] = include_bytes!("../../tests/fonts/HayateTestQuoteNone.ttf");
const QUOTE_MINUTE: &[u8] = include_bytes!("../../tests/fonts/HayateTestQuoteMinute.ttf");

/// 引用符を持つ 2 つの字体で、設定の字体と欧文の字体を分けて組んだときの (字, 字体)。
fn quote_faces(body: &str) -> Vec<(char, String)> {
    let mut engine = Engine::builder().system_fonts(false).build();
    engine.load_user_font_bytes(QUOTE_NONE).unwrap();
    engine.load_user_font_bytes(QUOTE_MINUTE).unwrap();
    let settings = LayoutSettings {
        font_family: "HayateTestQuoteNone".into(),
        latin_font_family: Some("HayateTestQuoteMinute".into()),
        ..LayoutSettings::default()
    };
    let mut session = engine.session(book("", body)).unwrap();
    let pages = session.layout_chapter(0, &settings).unwrap().pages;
    let state = engine.fonts().lock();
    pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|item| match item {
            DisplayItem::Glyph(glyph) => {
                let family = &state.system.db().face(glyph.font_id.0)?.families[0].0;
                Some((glyph.source_char(), family.clone()))
            }
            _ => None,
        })
        .filter(|(c, _)| matches!(c, '“' | '”'))
        .collect()
}

#[test]
fn ambiguous_punctuation_follows_the_language() {
    let all = |body: &str, family: &str| {
        let found = quote_faces(body);
        assert_eq!(found.len(), 2, "{body}: {found:?}");
        assert!(found.iter().all(|(_, f)| f == family), "{body}: {found:?}");
    };
    all("<p>“あ”</p>", "HayateTestQuoteNone");
    all("<p lang=\"en\">“あ”</p>", "HayateTestQuoteMinute");
    all("<p>あ</p><p lang=\"ja\">“”</p>", "HayateTestQuoteNone");
}

#[test]
fn a_run_with_right_to_left_letters_is_not_split() {
    let found = faces(book("", "<p>abc אב</p>"), &latin());
    let a = found.iter().find(|(c, _)| *c == 'a').unwrap();
    assert_eq!(a.1, "HayateTestSerif", "{found:?}");
}

#[test]
fn a_character_the_latin_font_lacks_stays_in_the_setting_font_and_offsets_do_not_move() {
    let body = "<p>abdc <ruby>ab<rt>cd</rt></ruby> ace</p>";
    assert_latin(&faces(book("", body), &latin()), "abc");
    let offsets = |settings: &LayoutSettings| -> Vec<(char, u32)> {
        let engine = engine();
        let mut session = engine.session(book("", body)).unwrap();
        session
            .layout_chapter(0, settings)
            .unwrap()
            .pages
            .iter()
            .flat_map(|page| &page.items)
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some((g.source_char(), g.char_offset)),
                _ => None,
            })
            .collect()
    };
    assert_eq!(offsets(&latin()), offsets(&settings()));
}

/// 本の字体に進むのは、設定の並びのどの字体も持たない字だけ。
#[test]
fn override_tries_the_whole_setting_list_before_the_book_font() {
    let css = "@font-face { font-family: Emb; src: url(f.ttf) } p { font-family: Emb }";
    let mut embedded = book(css, "<p>ad漢</p>");
    embedded
        .fonts
        .insert("f.ttf".to_string(), Arc::new(SERIF.to_vec()));
    let over = LayoutSettings {
        font_family: "HayateTestHinted, HayateTestSerif".into(),
        override_css_font_family: true,
        ..LayoutSettings::default()
    };
    let found = faces(embedded, &over);
    assert!(found.iter().all(|(_, f)| f != BOOK), "{found:?}");
}

#[test]
fn override_keeps_the_families_of_the_user_sheet() {
    let css = "p { font-family: HayateTestSerif }";
    let mut over = settings();
    over.override_css_font_family = true;
    over.user_css = Some("p { font-family: HayateTestHinted }".into());
    assert_latin(&faces(book(css, "<p>abc</p>"), &over), "abc");
    over.user_css = Some("p { font-family: HayateTestHinted !important }".into());
    assert_latin(&faces(book(css, "<p>abc</p>"), &over), "abc");
}

#[test]
fn latin_letters_in_a_ruby_take_the_latin_font() {
    let body = "<p><ruby>あ<rt>abc</rt></ruby><ruby>abc<rt>い</rt></ruby></p>";
    let found = faces(book("", body), &latin());
    assert_eq!(found.len(), 8, "{found:?}");
    assert_latin(&found, "abc");
}

/// 置き換えの設定で利用者のシートが `body` に字体を書いても、`code` と `pre` は等幅のままで、
/// 利用者が `code` に書いた字体はそこでも効く。
#[test]
fn override_keeps_monospace_under_an_inherited_family_of_the_user_sheet() {
    let body = "<p>aaa</p><p><code>bbb</code></p><pre>ccc</pre>";
    let mut over = settings();
    over.override_css_font_family = true;
    over.user_css = Some("body { font-family: HayateTestHinted }".into());
    assert_latin(&faces(book("", body), &over), "a");
    over.user_css = Some(
        "body { font-family: HayateTestHinted } code { font-family: HayateTestHinted }".into(),
    );
    assert_latin(&faces(book("", body), &over), "ab");
}

/// 欧文の字体と埋め込みの和文の字体を持つ本を置き換えの設定で組むと、欧文の字体に無い字は、本の字体で
/// なく本文の明朝で組む。
#[test]
fn override_sets_japanese_in_the_mincho_and_not_in_the_book_font() {
    use super::mincho_tests::add_file;

    let mut db = fontdb::Database::new();
    add_file(&mut db, "Latin Only", "HayateTestHinted.ttf");
    add_file(&mut db, "Noto Serif CJK JP", "HayateTestSerif.ttf");
    add_file(&mut db, "Embedded", "HayateTestSerif.ttf");
    let mut fs = crate::fonts::new_font_system("ja".to_string(), db).with_os(Os::Unix);
    let aliases = [FontAlias {
        family: "emb".into(),
        weight: 400,
        weight_max: 400,
        italic: false,
        actual: "Embedded".into(),
        unicode_ranges: Default::default(),
        lazy: false,
        declared: Vec::new(),
    }];
    let book = book("p { font-family: Emb }", "<p>a漢</p>");
    for (family, latin) in [("Latin Only, serif", None), ("serif", Some("Latin Only"))] {
        let settings = LayoutSettings {
            font_family: family.into(),
            latin_font_family: latin.map(Into::into),
            override_css_font_family: true,
            ..LayoutSettings::default()
        };
        let outcome = super::layout_chapter(&mut fs, &book, 0, &settings, &aliases);
        let found: Vec<String> = outcome
            .pages
            .iter()
            .flat_map(|page| &page.items)
            .filter_map(|item| match item {
                DisplayItem::Glyph(g) => Some(fs.db().face(g.font_id.0)?.families[0].0.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(found, ["Latin Only", "Noto Serif CJK JP"], "{family}");
    }
}
