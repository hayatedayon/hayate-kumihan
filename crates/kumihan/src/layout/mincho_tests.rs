//! 本文の家族（設定の `font_family`）が入っていないときの明朝と、`font_family` の並びと総称の語。
//!
//! 合成の面はどれも同じ字体なので、どの家族が選ばれたかだけを見る。

use super::element_language_tests::book_of;
use crate::font_order::{HanForm, Os};
use crate::fonts::FontSystem;
use crate::{Book, LayoutSettings, WritingMode};
use fontdb::{Database, Language, Style, Weight};
use std::collections::HashMap;

/// 合成の面のうち `without` の家族を除き、`added`（家族と太さ）を足した一覧。
pub(super) fn system(os: Os, locale: &str, without: &[&str], added: &[(&str, u16)]) -> FontSystem {
    let mut db = Database::new();
    let ids = crate::test_faces::install(&mut db);
    let template = db.face(ids[0]).expect("面がある").clone();
    for id in ids {
        let gone = db
            .face(id)
            .is_some_and(|f| without.contains(&f.families[0].0.as_str()));
        if gone {
            db.remove_face(id);
        }
    }
    for &(family, weight) in added {
        let mut info = template.clone();
        info.families = vec![(family.to_string(), Language::English_UnitedStates)];
        info.post_script_name = format!("{family}-{weight}");
        info.weight = Weight(weight);
        info.style = Style::Normal;
        db.push_face_info(info);
    }
    crate::fonts::new_font_system(locale.to_string(), db).with_os(os)
}

/// 表の明朝を全部持つ一覧（合成の面の Yu Mincho・Hiragino Mincho ProN・Noto Serif CJK JP は外して足し直す）。
fn all_mincho(os: Os, locale: &str) -> FontSystem {
    let names = [
        "Yu Mincho",
        "MS Mincho",
        "SimSun",
        "PMingLiU",
        "MingLiU_HKSCS",
        "Batang",
        "Hiragino Mincho ProN",
        "Songti SC",
        "Songti TC",
        "AppleMyungjo",
        "Noto Serif CJK JP",
        "Noto Serif CJK SC",
        "Noto Serif CJK TC",
        "Noto Serif CJK HK",
        "Noto Serif CJK KR",
        "Noto Serif JP",
        "Noto Serif SC",
        "Noto Serif TC",
        "Noto Serif KR",
    ];
    let added: Vec<(&str, u16)> = names.iter().map(|&n| (n, 400)).collect();
    system(os, locale, &names, &added)
}

pub(super) fn settings(family: &str) -> LayoutSettings {
    LayoutSettings {
        font_family: family.to_string(),
        writing_mode: Some(WritingMode::Horizontal),
        ..LayoutSettings::default()
    }
}

/// 本文の字ごとの、最初の字形の面（`家族/太さ`）。
pub(super) fn faces(
    fs: &mut FontSystem,
    book: &Book,
    settings: &LayoutSettings,
) -> HashMap<char, String> {
    let plain: Vec<char> = crate::html::parse_chapter(&book.chapters[0].xhtml, "c.xhtml")
        .plain_text
        .chars()
        .collect();
    let outcome = super::layout_chapter(fs, book, 0, settings, &[]);
    let mut out = HashMap::new();
    for item in outcome.pages.iter().flat_map(|page| &page.items) {
        let crate::display::DisplayItem::Glyph(glyph) = item else {
            continue;
        };
        if let Some(c) = plain.get(glyph.char_offset as usize) {
            let face = fs.db().face(glyph.font_id.0).expect("面がある");
            out.entry(*c)
                .or_insert_with(|| format!("{}/{}", face.families[0].0, face.weight.0));
        }
    }
    out
}

/// `<p style="…">本</p>` の `本` の面。
fn face_of(fs: &mut FontSystem, style: &str, family: &str) -> String {
    let book = book_of(&format!(
        "<html><body><p style='{style}'>本</p></body></html>"
    ));
    faces(fs, &book, &settings(family))
        .remove(&'本')
        .expect("字がある")
}

fn in_book(language: &str) -> Book {
    let mut book = book_of("<html><body><p>本</p></body></html>");
    book.metadata.language = Some(language.into());
    book
}

const TABLE: [(Os, &str, &str); 15] = [
    (Os::Windows, "ja", "Yu Mincho"),
    (Os::Windows, "zh-CN", "SimSun"),
    (Os::Windows, "zh-TW", "PMingLiU"),
    (Os::Windows, "zh-HK", "MingLiU_HKSCS"),
    (Os::Windows, "ko", "Batang"),
    (Os::Macos, "ja", "Hiragino Mincho ProN"),
    (Os::Macos, "zh-CN", "Songti SC"),
    (Os::Macos, "zh-TW", "Songti TC"),
    (Os::Macos, "zh-HK", "Songti TC"),
    (Os::Macos, "ko", "AppleMyungjo"),
    (Os::Unix, "ja", "Noto Serif CJK JP"),
    (Os::Unix, "zh-CN", "Noto Serif CJK SC"),
    (Os::Unix, "zh-TW", "Noto Serif CJK TC"),
    (Os::Unix, "zh-HK", "Noto Serif CJK HK"),
    (Os::Unix, "ko", "Noto Serif CJK KR"),
];

#[test]
fn a_missing_body_family_gives_the_mincho_of_the_language_of_the_book() {
    for (os, language, family) in TABLE {
        let got = faces(
            &mut all_mincho(os, "ja"),
            &in_book(language),
            &settings("Nosuch"),
        );
        assert_eq!(got[&'本'], format!("{family}/400"), "{os:?} {language}");
    }
}

#[test]
fn the_region_is_the_book_then_the_default_language_then_the_os() {
    let mut fs = all_mincho(Os::Windows, "ko");
    let book = book_of("<html><body><p>本</p></body></html>");
    assert_eq!(
        faces(&mut fs, &book, &settings("Nosuch"))[&'本'],
        "Batang/400"
    );
    let with_default = LayoutSettings {
        default_language: Some("zh-CN".to_string()),
        ..settings("Nosuch")
    };
    assert_eq!(faces(&mut fs, &book, &with_default)[&'本'], "SimSun/400");
    assert_eq!(
        faces(&mut fs, &in_book("ja"), &with_default)[&'本'],
        "Yu Mincho/400"
    );
}

#[test]
fn the_language_of_an_element_does_not_change_the_body_family() {
    let mut fs = all_mincho(Os::Windows, "ja");
    let book = book_of("<html><body><p>本<span lang=\"zh-CN\">漢a</span></p></body></html>");
    let got = faces(&mut fs, &book, &settings("Nosuch"));
    for c in ['本', '漢', 'a'] {
        assert_eq!(got[&c], "Yu Mincho/400", "{c}");
    }
}

#[test]
fn the_second_family_of_the_table_is_used_when_the_first_is_missing() {
    let mut fs = system(Os::Windows, "ja", &["Yu Mincho"], &[("MS Mincho", 400)]);
    assert_eq!(face_of(&mut fs, "", "Nosuch"), "MS Mincho/400");
    let mut fs = system(Os::Windows, "zh-HK", &[], &[("PMingLiU", 400)]);
    assert_eq!(face_of(&mut fs, "", "Nosuch"), "PMingLiU/400");
}

#[test]
fn without_a_mincho_the_text_is_drawn_by_the_fallback_table_as_before() {
    let without = ["Yu Mincho", "Hiragino Mincho ProN", "Noto Serif CJK JP"];
    for (os, gothic) in [
        (Os::Windows, "Yu Gothic/400"),
        (Os::Macos, "Hiragino Sans/300"),
        (Os::Unix, "Noto Sans CJK JP/400"),
    ] {
        let mut fs = system(os, "ja", &without, &[]);
        assert_eq!(face_of(&mut fs, "", "Nosuch"), gothic, "{os:?}");
    }
}

#[test]
fn an_installed_body_family_is_used_as_it_is() {
    for os in [Os::Windows, Os::Macos, Os::Unix] {
        let mut fs = all_mincho(os, "ja");
        assert_eq!(face_of(&mut fs, "", "DejaVu Serif"), "DejaVu Serif/400");
        assert_eq!(
            face_of(&mut fs, "font-family: serif", "DejaVu Serif"),
            "DejaVu Serif/400"
        );
    }
}

#[test]
fn a_style_sheet_that_names_only_missing_families_gives_the_body_family() {
    for (os, _, mincho) in TABLE.into_iter().filter(|(_, l, _)| *l == "ja") {
        let mut fs = all_mincho(os, "ja");
        for style in [
            "font-family: \"Nosuch A\", serif",
            "font-family: \"Nosuch A\"",
            "font-family: \"Nosuch A\", \"Nosuch B\"",
            "font-family: __hayate_book_1",
        ] {
            assert_eq!(
                face_of(&mut fs, style, "Nosuch"),
                format!("{mincho}/400"),
                "{os:?} {style}"
            );
            assert_eq!(
                face_of(&mut fs, style, "DejaVu Serif"),
                "DejaVu Serif/400",
                "{os:?} {style}"
            );
        }
        // 総称やある家族が並びにあれば、そちら。
        assert_eq!(
            face_of(&mut fs, "font-family: \"Nosuch A\", DejaVu Sans", "Nosuch"),
            "DejaVu Sans/400"
        );
        assert_ne!(
            face_of(&mut fs, "font-family: \"Nosuch A\", sans-serif", "Nosuch"),
            format!("{mincho}/400")
        );
    }
}

#[test]
fn the_body_family_may_be_a_list() {
    let mut fs = all_mincho(Os::Windows, "ja");
    for (family, want) in [
        ("Nosuch, DejaVu Serif", "DejaVu Serif/400"),
        ("DejaVu Sans, DejaVu Serif", "DejaVu Sans/400"),
        ("\"Nosuch\", 'DejaVu Serif', serif", "DejaVu Serif/400"),
        (" , dejavu serif ", "DejaVu Serif/400"),
        ("Nosuch, serif, DejaVu Serif", "Yu Mincho/400"),
        ("Nosuch A, Nosuch B", "Yu Mincho/400"),
    ] {
        assert_eq!(face_of(&mut fs, "", family), want, "{family}");
    }
}

#[test]
fn the_generic_words_of_the_body_family_are_read_as_generics() {
    let mut fs = all_mincho(Os::Windows, "ja");
    assert_eq!(face_of(&mut fs, "", "serif"), "Yu Mincho/400");
    assert_eq!(face_of(&mut fs, "", " SERIF "), "Yu Mincho/400");
    // ほかの 4 つは、本の CSS に同じ総称を書いたのと同じ。
    for generic in ["sans-serif", "monospace", "cursive", "fantasy"] {
        let css = face_of(&mut fs, &format!("font-family: {generic}"), "Nosuch");
        assert_eq!(face_of(&mut fs, "", generic), css, "{generic}");
    }
    // 引用符で囲んだ語は、家族の名前。
    let mut fs = system(Os::Unix, "ja", &[], &[("monospace", 400)]);
    assert_eq!(face_of(&mut fs, "", "\"monospace\""), "monospace/400");
    assert_ne!(face_of(&mut fs, "", "monospace"), "monospace/400");
}

#[test]
fn bold_text_in_a_mincho_follows_the_rule_for_bold() {
    let mut fs = all_mincho(Os::Windows, "ja");
    assert_eq!(
        face_of(&mut fs, "font-weight: 700", "Nosuch"),
        "Yu Gothic/700"
    );
    let mut fs = system(
        Os::Windows,
        "ja",
        &["Yu Mincho"],
        &[("Yu Mincho", 400), ("Yu Mincho", 600)],
    );
    assert_eq!(
        face_of(&mut fs, "font-weight: 700", "Nosuch"),
        "Yu Mincho/600"
    );
    // 300 と 600 だけの家族は、400 の指定で 300 の面。
    let mut fs = system(
        Os::Macos,
        "ja",
        &["Hiragino Mincho ProN"],
        &[("Hiragino Mincho ProN", 300), ("Hiragino Mincho ProN", 600)],
    );
    assert_eq!(face_of(&mut fs, "", "Nosuch"), "Hiragino Mincho ProN/300");
    assert_eq!(
        face_of(&mut fs, "font-weight: 700", "Nosuch"),
        "Hiragino Mincho ProN/600"
    );
}

#[test]
fn italic_text_stays_in_the_mincho() {
    let mut fs = all_mincho(Os::Windows, "ja");
    assert_eq!(
        face_of(&mut fs, "font-style: italic", "Nosuch"),
        "Yu Mincho/400"
    );
}

/// 本の字体に太字が無いときの太字は、今までどおり表の太字で、本文の明朝には向けない。
#[test]
fn bold_left_to_the_system_by_a_book_font_is_drawn_by_the_table() {
    const BOOK_FACE: &str = "\u{1}kumihan-book-test";
    let mut fs = all_mincho(Os::Windows, "ja");
    let mut info = fs.db().faces().next().expect("面がある").clone();
    info.families = [BOOK_FACE, crate::fonts::BOOK_FAMILY_MARKER]
        .map(|name| (name.to_string(), Language::English_UnitedStates))
        .to_vec();
    info.post_script_name = "BookFace".to_string();
    info.weight = Weight(400);
    fs.db_mut().push_face_info(info);
    let alias = crate::FontAlias {
        family: "emb".to_string(),
        weight: 400,
        weight_max: 400,
        italic: false,
        actual: BOOK_FACE.to_string(),
        unicode_ranges: Vec::new(),
    };
    let book =
        book_of("<html><body><p style='font-family: emb; font-weight: 700'>本</p></body></html>");
    let outcome = super::layout_chapter(&mut fs, &book, 0, &settings("Nosuch"), &[alias]);
    let glyph = outcome
        .pages
        .iter()
        .flat_map(|page| &page.items)
        .find_map(|item| match item {
            crate::display::DisplayItem::Glyph(glyph) => Some(glyph),
            _ => None,
        })
        .expect("字がある");
    let face = fs.db().face(glyph.font_id.0).expect("面がある");
    assert_eq!(
        (face.families[0].0.as_str(), face.weight.0),
        ("Yu Gothic", 700)
    );
}

#[test]
fn the_body_family_setting_is_read_like_a_css_list() {
    use super::SettingFamily::{CursiveOrFantasy, Monospace, Name, SansSerif, Serif};
    let read = |list: &'static str| super::setting_families(list).collect::<Vec<_>>();
    assert_eq!(read("Noto Serif CJK JP"), [Name("Noto Serif CJK JP")]);
    assert_eq!(
        read(" \"A, B\" , 'C' ,, Foo's Font, SERIF,sans-serif, monospace, cursive, Fantasy"),
        [
            Name("A, B"),
            Name("C"),
            Name("Foo's Font"),
            Serif,
            SansSerif,
            Monospace,
            CursiveOrFantasy,
            CursiveOrFantasy,
        ]
    );
    // CSS の総称の名前でない `sans`・`mono` と、引用符で囲んだ語は、家族の名前。閉じない引用符は、
    // そのまま名前の字。
    assert_eq!(
        read("sans, mono, \"serif\", 'open"),
        [Name("sans"), Name("mono"), Name("serif"), Name("'open")]
    );
    assert_eq!(read(""), []);
    assert_eq!(read(" , \"\" "), []);
    let svg = |list: &'static str, os, han| {
        super::svg_setting_families(list, os, han).collect::<Vec<_>>()
    };
    assert_eq!(
        svg("Yu Mincho, serif", Os::Windows, HanForm::Ja),
        ["yu mincho", "serif"]
    );
    assert_eq!(
        svg("serif", Os::Unix, HanForm::Ja),
        ["noto serif cjk jp", "noto serif jp"]
    );
    assert_eq!(
        svg("serif", Os::Unix, HanForm::Ko),
        ["noto serif cjk kr", "noto serif kr"]
    );
}

/// 既定の設定は `serif` で、どの OS でも本の言語の明朝になる。Linux の日本語の本は Noto Serif CJK JP。
#[test]
fn the_default_settings_give_the_mincho_of_the_language_of_the_book() {
    assert_eq!(LayoutSettings::default().font_family, "serif");
    for (os, language, family) in TABLE {
        let got = faces(
            &mut all_mincho(os, "ja"),
            &in_book(language),
            &LayoutSettings::default(),
        );
        assert_eq!(got[&'本'], format!("{family}/400"), "{os:?} {language}");
    }
}

/// 総称を書かずに、入っていない中国語の家族だけを名指しした本文も、既定の設定なら本の言語の明朝になる。
/// アプリが家族の名前を指定したときは、その家族。
#[test]
fn a_chinese_book_naming_only_a_missing_family_gets_the_mincho_of_its_language_by_default() {
    let mut fs = system(Os::Unix, "ja", &[], &[("Noto Serif CJK SC", 400)]);
    let mut book = book_of("<html><body><p style='font-family: SimSun'>汉字</p></body></html>");
    book.metadata.language = Some("zh-CN".into());
    assert_eq!(
        faces(&mut fs, &book, &LayoutSettings::default())[&'汉'],
        "Noto Serif CJK SC/400"
    );
    assert_eq!(
        faces(&mut fs, &book, &settings("Noto Serif CJK JP"))[&'汉'],
        "Noto Serif CJK JP/400"
    );
}

/// 本の CSS の家族名は、大文字と小文字が違うだけなら、入っている家族。
#[test]
fn family_names_in_a_style_sheet_ignore_letter_case() {
    let mut fs = all_mincho(Os::Windows, "ja");
    for style in [
        "font-family: \"Yu Mincho\"",
        "font-family: \"yu mincho\"",
        "font-family: YU MINCHO, sans-serif",
        "font-family: \"Nosuch\", yu MINCHO",
    ] {
        assert_eq!(
            face_of(&mut fs, style, "DejaVu Serif"),
            "Yu Mincho/400",
            "{style}"
        );
    }
}

/// Windows と macOS は、OS の明朝が無いときだけ、地域の Noto の明朝を使う（OS の明朝があるときは上の
/// `a_missing_body_family_…` が、Noto も入った一覧で確かめる）。
#[test]
fn without_the_mincho_of_the_os_the_noto_mincho_of_the_region_is_used() {
    for (os, language, _) in TABLE {
        if os == Os::Unix {
            continue;
        }
        let (_, _, noto) = TABLE
            .into_iter()
            .find(|&(o, l, _)| o == Os::Unix && l == language)
            .expect("地域がある");
        let without = ["Yu Mincho", "Hiragino Mincho ProN", "Noto Serif CJK JP"];
        let mut fs = system(os, "ja", &without, &[(noto, 400)]);
        let got = faces(&mut fs, &in_book(language), &settings("Nosuch"));
        assert_eq!(got[&'本'], format!("{noto}/400"), "{os:?} {language}");
    }
    // 表の 2 番目の名前も同じ並び。
    let mut fs = system(
        Os::Windows,
        "ja",
        &["Yu Mincho", "Noto Serif CJK JP"],
        &[("Noto Serif JP", 400)],
    );
    assert_eq!(face_of(&mut fs, "", "serif"), "Noto Serif JP/400");
}
