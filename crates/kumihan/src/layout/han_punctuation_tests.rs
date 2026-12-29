//! 約物・全角の記号だけの語（文字種が空になる語）が、漢字と同じ地域の家族で組まれる。
//!
//! 字体が漢字の字形を持たない家族（アラビア文字の面）を指定し、表が決める家族を見る。約物だけの語を作るため、
//! 約物を別の `span`（色の違い）に入れる。字ごとに家族を調べるので、本文の字は互いに違う字にする。

use super::book_language_tests::{expected_family, font_system};
use super::element_language_tests::book_of;
use crate::book::Book;
use crate::font_order::{HanForm, Os};
use crate::{LayoutSettings, WritingMode};
use std::collections::HashMap;

const OSES: [Os; 3] = [Os::Unix, Os::Windows, Os::Macos];
const FORMS: [(HanForm, &str); 5] = [
    (HanForm::Ja, "ja"),
    (HanForm::Ko, "ko"),
    (HanForm::Sc, "zh-CN"),
    (HanForm::Tc, "zh-TW"),
    (HanForm::Hk, "zh-HK"),
];

/// 約物だけの語（`span` ごとに別の語）。字は `FACES` の面が持つものから選ぶ。
const SYMBOLS: [char; 6] = ['、', '「', '！', '？', '（', '：'];

fn symbol_book(lang: &str) -> Book {
    let mut body = String::new();
    for (i, c) in SYMBOLS.iter().enumerate() {
        let letter = ['本', '語', '字', '文', '書', '読'][i];
        body.push_str(&format!("{letter}<span style=\"color:red\">{c}</span>"));
    }
    let attr = if lang.is_empty() {
        String::new()
    } else {
        format!(" lang=\"{lang}\"")
    };
    book_of(&format!("<html><body><p{attr}>{body}</p></body></html>"))
}

/// 字（本文の字）ごとの、最初の字形の家族。
fn families_in(
    book: &Book,
    os: Os,
    locale: &str,
    settings: LayoutSettings,
) -> HashMap<char, String> {
    families_with(book, os, locale, settings, false)
}

/// `families_in` と同じ。`latin_only` のときは、共通の表の家族の面を欧文だけの字体に替える（欧文と共用の
/// 約物も、共通の表の面が持たず、地域の表から出る）。
fn families_with(
    book: &Book,
    os: Os,
    locale: &str,
    settings: LayoutSettings,
    latin_only: bool,
) -> HashMap<char, String> {
    let mut fs = font_system(os, locale);
    if latin_only {
        latin_only_common_faces(&mut fs, os);
    }
    let plain: Vec<char> = crate::html::parse_chapter(&book.chapters[0].xhtml, "c.xhtml")
        .plain_text
        .chars()
        .collect();
    let outcome = super::layout_chapter(&mut fs, book, 0, &settings, &[]);
    let mut out = HashMap::new();
    for page in &outcome.pages {
        for item in &page.items {
            let crate::display::DisplayItem::Glyph(glyph) = item else {
                continue;
            };
            // まとまりの 2 つ目より後の字形は長さ 0 で次の字の位置にあるので、除く。
            let own = plain
                .get(glyph.char_offset as usize)
                .filter(|_| glyph.char_len > 0);
            if let Some(c) = own {
                let face = fs.db().face(glyph.font_id.0).expect("面がある");
                out.entry(*c).or_insert_with(|| face.families[0].0.clone());
            }
        }
    }
    out
}

fn settings(mode: WritingMode, family: &str, default_language: Option<&str>) -> LayoutSettings {
    LayoutSettings {
        font_family: family.to_string(),
        writing_mode: Some(mode),
        default_language: default_language.map(str::to_string),
        ..LayoutSettings::default()
    }
}

const ARABIC: &str = "Noto Sans Arabic";

fn assert_symbols(got: &HashMap<char, String>, os: Os, han: HanForm, what: &str) {
    for c in SYMBOLS {
        assert_eq!(
            got.get(&c).map(String::as_str),
            Some(expected_family(os, han)),
            "{what} {os:?} {han:?} {c}"
        );
    }
}

/// 要素の言語が、約物だけの語にも効く（5 つの地域 × 3 つの OS）。
#[test]
fn a_word_of_punctuation_follows_the_language_of_its_element() {
    for os in OSES {
        for (han, lang) in FORMS {
            let got = families_in(
                &symbol_book(lang),
                os,
                "en-US",
                settings(WritingMode::Horizontal, ARABIC, None),
            );
            assert_symbols(&got, os, han, "element");
        }
    }
}

/// 本の言語（`default_language`）と、本の `Metadata` の言語が、約物だけの語にも効く。
#[test]
fn a_word_of_punctuation_follows_the_language_of_the_book() {
    for os in OSES {
        for (han, lang) in FORMS {
            let got = families_in(
                &symbol_book(""),
                os,
                "en-US",
                settings(WritingMode::Horizontal, ARABIC, Some(lang)),
            );
            assert_symbols(&got, os, han, "default_language");
            let mut book = symbol_book("");
            book.metadata.language = Some(lang.to_string());
            let got = families_in(
                &book,
                os,
                "en-US",
                settings(WritingMode::Horizontal, ARABIC, None),
            );
            assert_symbols(&got, os, han, "metadata");
        }
    }
}

/// 言語が何も無いときは、OS の言語（ここでは `ko`）で決まる。
#[test]
fn a_word_of_punctuation_follows_the_system_language_without_any_other() {
    for os in OSES {
        let got = families_in(
            &symbol_book(""),
            os,
            "ko",
            settings(WritingMode::Horizontal, ARABIC, None),
        );
        assert_symbols(&got, os, HanForm::Ko, "system");
    }
}

/// 縦書きでも同じ。
#[test]
fn a_word_of_punctuation_follows_the_region_in_vertical_writing() {
    for os in OSES {
        for (han, lang) in FORMS {
            let got = families_in(
                &symbol_book(lang),
                os,
                "en-US",
                settings(WritingMode::Vertical, ARABIC, None),
            );
            assert_symbols(&got, os, han, "vertical");
        }
    }
}

/// 指定の家族がその字を持つときは、指定の家族が先で、地域によって変わらない。
#[test]
fn a_family_that_has_the_punctuation_is_used_as_it_was() {
    for os in OSES {
        for (_, lang) in FORMS {
            let got = families_in(
                &symbol_book(lang),
                os,
                "en-US",
                settings(WritingMode::Horizontal, "DejaVu Serif", None),
            );
            for c in SYMBOLS {
                assert_eq!(
                    got.get(&c).map(String::as_str),
                    Some("DejaVu Serif"),
                    "{os:?} {lang} {c}"
                );
            }
        }
    }
}

fn shared_book(lang: &str) -> Book {
    let attr = if lang.is_empty() {
        String::new()
    } else {
        format!(" lang=\"{lang}\"")
    };
    book_of(&format!(
        "<html><body><p{attr}>a<span style=\"color:red\">…</span>b<span style=\"color:red\">,</span>c<span style=\"color:red\">!</span></p></body></html>"
    ))
}

fn shared_families(
    book: &Book,
    os: Os,
    locale: &str,
    default_language: Option<&str>,
) -> HashMap<char, String> {
    families_in(
        book,
        os,
        locale,
        settings(WritingMode::Horizontal, ARABIC, default_language),
    )
}

/// ASCII の約物だけの語は、地域によらない（今まで通り、共通の表）。
#[test]
fn an_ascii_punctuation_word_does_not_follow_the_region() {
    for os in OSES {
        let base = shared_families(&shared_book("en"), os, "en-US", None);
        for (_, lang) in FORMS {
            let got = shared_families(&shared_book(lang), os, "en-US", None);
            for c in [',', '!'] {
                assert_eq!(got.get(&c), base.get(&c), "{os:?} {lang} {c}");
                assert!(base.contains_key(&c), "{os:?} {c}");
            }
        }
    }
}

/// 欧文と共用の約物（`…`）だけの語は、本・要素・設定の言語が漢字の地域を決めているときは、その地域の家族
/// （全角の字形）で組む。
#[test]
fn a_shared_punctuation_word_follows_a_language_that_decides_the_region() {
    for os in OSES {
        for (han, lang) in FORMS {
            let want = Some(expected_family(os, han));
            let by_element = shared_families(&shared_book(lang), os, "en-US", None);
            assert_eq!(
                by_element.get(&'…').map(String::as_str),
                want,
                "element {os:?} {lang}"
            );
            let by_setting = shared_families(&shared_book(""), os, "en-US", Some(lang));
            assert_eq!(
                by_setting.get(&'…').map(String::as_str),
                want,
                "setting {os:?} {lang}"
            );
            let mut book = shared_book("");
            book.metadata.language = Some(lang.to_string());
            let by_book = shared_families(&book, os, "en-US", None);
            assert_eq!(
                by_book.get(&'…').map(String::as_str),
                want,
                "book {os:?} {lang}"
            );
        }
    }
}

/// 言語が地域を決めないとき（言語が無い、`en`）は、OS の言語が日本語・中国語・韓国語でも今まで通り。
#[test]
fn a_shared_punctuation_word_is_as_it_was_without_a_language_that_decides_the_region() {
    for os in OSES {
        let english = shared_families(&shared_book("en"), os, "en-US", None);
        let ellipsis = english.get(&'…').expect("…").clone();
        for locale in ["en-US", "ja", "ko", "zh-CN", "zh-TW"] {
            for (book, default) in [
                (shared_book(""), None),
                (shared_book("en"), None),
                (shared_book(""), Some("en")),
                (shared_book("fr"), None),
            ] {
                let got = shared_families(&book, os, locale, default);
                assert_eq!(
                    got.get(&'…'),
                    Some(&ellipsis),
                    "{os:?} {locale} {default:?}"
                );
                for region in FORMS.iter().map(|(han, _)| expected_family(os, *han)) {
                    assert_ne!(ellipsis, region, "{os:?}");
                }
            }
        }
    }
}

/// 日本語の本の中の、`lang="en"` の段落の `…` は、外側の地域でなく、欧文と共用の字の今まで通りの家族になる
/// （要素の言語が、漢字の地域を決めない言語だと分かるので、欧文と共用の約物の旗だけが下りる）。
#[test]
fn an_english_paragraph_inside_a_japanese_book_does_not_take_the_region_for_a_shared_word() {
    for os in OSES {
        let english = shared_families(&shared_book("en"), os, "en-US", None);
        let ellipsis = english.get(&'…').expect("…");
        for lang in ["ja", "ko"] {
            let got = shared_families(&shared_book("en"), os, "en-US", Some(lang));
            assert_eq!(got.get(&'…'), Some(ellipsis), "{os:?} {lang}");
        }
    }
}

/// 要素ごとの言語（`<div lang=外側><p lang=内側>…`）。`glued` なら `a…b`（欧文の字に付いた 1 つの語）、
/// そうでなければ色の違う `span` に入れた単独の `…`（子の要素。`lang` は持たない）。
///
/// 試験用の面は、`…` だけが欧文と共用の約物の字形を持つ（`—`・`‥` などは、どの面にも無い）ので、
/// `—` は組んで確かめられない。`—`・`―`・`“` の語の扱いは、`font_order` の単体の試験で固定している。
fn nested_book(outer: &str, inner: Option<&str>, glued: bool) -> Book {
    let inner_attr = inner.map_or(String::new(), |v| format!(" lang=\"{v}\""));
    let outer_attr = if outer.is_empty() {
        String::new()
    } else {
        format!(" lang=\"{outer}\"")
    };
    let text = if glued {
        "a…b".to_string()
    } else {
        "a<span style=\"color:red\">…</span>b".to_string()
    };
    book_of(&format!(
        "<html><body><div{outer_attr}><p{inner_attr}>{text}</p></div></body></html>"
    ))
}

/// 共通の表の面を欧文だけの字体にして、`…` の家族を、単独の語と欧文に付いた語で見る。
fn ellipsis_families(
    book_of_form: impl Fn(bool) -> Book,
    os: Os,
) -> (Option<String>, Option<String>) {
    let one = |glued| {
        families_with(
            &book_of_form(glued),
            os,
            "en-US",
            settings(WritingMode::Horizontal, ARABIC, None),
            true,
        )
        .get(&'…')
        .cloned()
    };
    (one(false), one(true))
}

fn region_pair(os: Os, han: HanForm) -> (Option<String>, Option<String>) {
    let family = Some(expected_family(os, han).to_string());
    (family.clone(), family)
}

/// 地域を決める言語の中の、地域を決めない言語の要素（`en`・`fr`）では、単独の `…` も、欧文に付いた
/// `a…b` の `…` も、欧文と共用の字の今まで通りの家族になる（子の要素にも引き継ぐ）。内側の `lang="ko"`
/// でまた地域の家族になる。空の値・読めない値・言語が決まらない値は、外側のまま。
#[test]
fn an_element_language_that_decides_no_region_lowers_the_flag_of_shared_punctuation() {
    for os in OSES {
        let at = |outer: &str, inner: Option<&str>| {
            ellipsis_families(|glued| nested_book(outer, inner, glued), os)
        };
        let plain = at("en", None);
        // 総当たりの先頭が日本の家族なので、日本以外の地域の家族でないことを見る。
        for (han, _) in FORMS.iter().filter(|(han, _)| *han != HanForm::Ja) {
            assert_ne!(
                plain.0.as_deref(),
                Some(expected_family(os, *han)),
                "{os:?}"
            );
        }
        assert_eq!(at("ko", None), region_pair(os, HanForm::Ko));
        // 外側が地域を決め、内側が決めない: 旗が下りる。
        for inner in ["en", "en-US", "fr", "de_DE", "EN", "pt-BR", "eng"] {
            assert_eq!(at("ko", Some(inner)), plain, "{os:?} {inner}");
        }
        // 内側の地域を決める言語で、また立つ。外側が en でも。
        assert_eq!(at("ko", Some("zh-TW")), region_pair(os, HanForm::Tc));
        assert_eq!(at("en", Some("zh-TW")), region_pair(os, HanForm::Tc));
        // 空の値、読めない値、言語が決まらない値は、何も言わない（外側のまま）。
        for inner in ["", "  ", "!!", "123", "e", "x-private", "und", "mul", "zxx"] {
            assert_eq!(
                at("ko", Some(inner)),
                region_pair(os, HanForm::Ko),
                "{os:?} {inner:?}"
            );
        }
        // 札の主な言語だけを読む。後ろの部分が壊れていても `en` は `en`。
        assert_eq!(at("ko", Some("en-!!x")), plain, "{os:?}");
    }
}

/// 本の言語・設定の既定の言語が地域を決めているときも、要素の `lang="en"` の中は旗が下りる。内側が
/// 言語を持たなければ、本の言語の地域のまま。
#[test]
fn a_book_or_setting_language_is_lowered_by_an_inner_language_that_decides_no_region() {
    for os in OSES {
        let plain = ellipsis_families(|glued| nested_book("en", None, glued), os);
        let by_book = |inner: Option<&str>| {
            ellipsis_families(
                |glued| {
                    let mut book = nested_book("", inner, glued);
                    book.metadata.language = Some("zh-CN".to_string());
                    book
                },
                os,
            )
        };
        assert_eq!(by_book(Some("en")), plain, "{os:?}");
        assert_eq!(by_book(None), region_pair(os, HanForm::Sc), "{os:?}");
        let by_setting = families_with(
            &nested_book("", Some("en"), false),
            os,
            "en-US",
            settings(WritingMode::Horizontal, ARABIC, Some("ko")),
            true,
        );
        assert_eq!(by_setting.get(&'…'), plain.0.as_ref(), "{os:?}");
    }
}

// ---- 欧文以外の文字種の語に付いた全角の約物（Москва。） ----

/// 文字種ごとの語と、それに付ける約物（字ごとに違う字にして、字ごとの家族を見る）。
const FOREIGN_WORDS: [(&str, char); 7] = [
    ("Москва", '。'),
    ("Αθήνα", '、'),
    ("한글", '！'),
    ("مرحبا", '？'),
    ("שלום", '：'),
    ("สวัสดี", '（'),
    ("नमस्ते", '「'),
];

fn foreign_book(lang: &str, with_punctuation: bool) -> Book {
    let mut body = String::new();
    for (word, mark) in FOREIGN_WORDS {
        body.push('本');
        body.push_str(&format!("<span style=\"color:red\">{word}"));
        if with_punctuation {
            body.push(mark);
        }
        body.push_str("</span>");
    }
    book_of(&format!(
        "<html><body><p lang=\"{lang}\">{body}語</p></body></html>"
    ))
}

/// キリル・ギリシャ・アラビア・ヘブライ・タイ・デーヴァナーガリーの語に付いた約物は、元の字の表のあと、
/// 共通の表の後ろで、地域の表から引く（約物の家族が地域の家族になる）。ハングルの語は、ハングルの表（韓国の家族）が
/// 約物を持つので、本の地域によらず韓国の家族のまま（前から同じ）。語の字の家族は、約物があってもなくても同じ。
#[test]
fn a_fullwidth_mark_after_a_word_of_another_script_follows_the_region() {
    for os in OSES {
        for (han, lang) in FORMS {
            let with = families_with(
                &foreign_book(lang, true),
                os,
                "en-US",
                settings(WritingMode::Horizontal, ARABIC, None),
                true,
            );
            let without = families_with(
                &foreign_book(lang, false),
                os,
                "en-US",
                settings(WritingMode::Horizontal, ARABIC, None),
                true,
            );
            for (word, mark) in FOREIGN_WORDS {
                let want = if word == "한글" {
                    expected_family(os, HanForm::Ko)
                } else {
                    expected_family(os, han)
                };
                assert_eq!(
                    with.get(&mark).map(String::as_str),
                    Some(want),
                    "{os:?} {lang} {word}{mark}"
                );
                // 元の字の家族は変わらない。
                let letter = word.chars().next().expect("字");
                assert_eq!(
                    with.get(&letter),
                    without.get(&letter),
                    "{os:?} {lang} {word}"
                );
            }
        }
    }
}

/// 漢字・かなを含む語と、約物の無い語は、前と同じ（約物の家族は、もとから地域の表、約物の無い語は並びが変わらない）。
#[test]
fn a_word_with_han_or_without_a_mark_is_as_it_was_among_other_scripts() {
    for os in OSES {
        for (han, lang) in FORMS {
            let book = book_of(&format!(
                "<html><body><p lang=\"{lang}\"><span style=\"color:red\">Москва語。</span>\
                 <span style=\"color:red\">Αθήνα</span></p></body></html>"
            ));
            let got = families_with(
                &book,
                os,
                "en-US",
                settings(WritingMode::Horizontal, ARABIC, None),
                true,
            );
            assert_eq!(
                got.get(&'。').map(String::as_str),
                Some(expected_family(os, han)),
                "{os:?} {lang}"
            );
        }
    }
}

// ---- 欧文の字を含む語（欧文は共通の表の家族のまま、約物だけが地域の家族） ----

/// `ABC`（欧文だけの語）の字ごとの家族と、`abc。`・`ab（`・`c1、` の字ごとの家族を、同じ段落の
/// 色の違う `span`（別の語）に入れて組む。`attrs` は段落の属性、`style` は `span` の `style` に足すもの。
fn latin_with_punctuation(
    os: Os,
    lang: &str,
    family: &str,
    style: &str,
    aliases: &[crate::FontAlias],
    book_font: bool,
    css: &str,
) -> HashMap<char, String> {
    let words = [
        "<span style=\"color:red;STYLE\">ABC</span>",
        "<span style=\"color:red;STYLE\">abc。</span>",
        "<span style=\"color:red;STYLE\">ab（</span>",
        "<span style=\"color:red;STYLE\">c1、</span>",
    ]
    .join("本")
    .replace("STYLE", style);
    let xhtml =
        format!("<html><body><p lang=\"{lang}\">本{words}語</p></body></html><style>{css}</style>");
    let book = book_of(&xhtml);
    let mut fs = font_system(os, "en-US");
    // 「指定の家族が無い」場合は、本文の明朝にも当たらない一覧で、表の並びを見る。
    if family == "Nosuch" {
        crate::test_faces::remove_mincho(fs.db_mut());
    }
    latin_only_common_faces(&mut fs, os);
    if book_font {
        install_book_face(&mut fs);
    }
    let plain: Vec<char> = crate::html::parse_chapter(&book.chapters[0].xhtml, "c.xhtml")
        .plain_text
        .chars()
        .collect();
    let outcome = super::layout_chapter(
        &mut fs,
        &book,
        0,
        &settings(WritingMode::Horizontal, family, None),
        aliases,
    );
    let mut out = HashMap::new();
    for page in &outcome.pages {
        for item in &page.items {
            let crate::display::DisplayItem::Glyph(glyph) = item else {
                continue;
            };
            // まとまりの 2 つ目より後の字形は長さ 0 で次の字の位置にあるので、除く。
            let own = plain
                .get(glyph.char_offset as usize)
                .filter(|_| glyph.char_len > 0);
            if let Some(c) = own {
                let face = fs.db().face(glyph.font_id.0).expect("面がある");
                out.entry(*c).or_insert_with(|| face.families[0].0.clone());
            }
        }
    }
    out
}

/// 共通の表の家族の面の字形を、欧文と数字だけ（約物は無い）の字体に替える。合成の面は、どれも同じ字体
/// （和文の約物を持つ）なので、そのままでは共通の表の家族が約物も持ってしまう。実際の欧文の字体
/// （`DejaVu Sans` など）は和文の約物を持たない。
fn latin_only_common_faces(fs: &mut crate::fonts::FontSystem, os: Os) {
    let latin: std::sync::Arc<dyn AsRef<[u8]> + Send + Sync> =
        std::sync::Arc::new(include_bytes!("../../tests/fonts/HayateTestHinted.ttf").to_vec());
    let ids: Vec<fontdb::ID> = fs
        .db()
        .faces()
        .filter(|f| {
            f.families
                .iter()
                .any(|(name, _)| os.common().contains(&name.as_str()))
        })
        .map(|f| f.id)
        .collect();
    assert!(!ids.is_empty());
    for id in ids {
        let mut info = fs.db().face(id).expect("面がある").clone();
        info.source = fontdb::Source::Binary(latin.clone());
        info.index = 0;
        fs.db_mut().remove_face(id);
        fs.db_mut().push_face_info(info);
    }
}

const BOOK_FACE: &str = "\u{1}kumihan-book-test";

/// 本の字体（太さ 400 だけ）の面を 1 つ足す。
fn install_book_face(fs: &mut crate::fonts::FontSystem) {
    let template = fs
        .db()
        .faces()
        .find(|f| f.weight == fontdb::Weight(400))
        .expect("面がある")
        .clone();
    let mut info = template;
    info.families = vec![
        (
            BOOK_FACE.to_string(),
            fontdb::Language::English_UnitedStates,
        ),
        (
            crate::fonts::BOOK_FAMILY_MARKER.to_string(),
            fontdb::Language::English_UnitedStates,
        ),
    ];
    info.post_script_name = "BookFace".to_string();
    fs.db_mut().push_face_info(info);
}

fn book_alias() -> crate::FontAlias {
    crate::FontAlias {
        family: "emb".to_string(),
        weight: 400,
        weight_max: 400,
        italic: false,
        actual: BOOK_FACE.to_string(),
        unicode_ranges: Default::default(),
        lazy: false,
        declared: Vec::new(),
    }
}

/// 欧文の字（`abc。` の abc など）が `ABC`（欧文だけの語）と同じ家族で、約物（。（）だけが地域の家族。
fn assert_latin_stays_and_punctuation_follows(
    got: &HashMap<char, String>,
    os: Os,
    han: HanForm,
    what: &str,
) {
    let latin = got.get(&'A').expect("ABC");
    for c in ['B', 'C', 'a', 'b', 'c', '1'] {
        assert_eq!(got.get(&c), Some(latin), "{what} {os:?} {han:?} {c}");
    }
    for c in ['。', '（', '、'] {
        assert_eq!(
            got.get(&c).map(String::as_str),
            Some(expected_family(os, han)),
            "{what} {os:?} {han:?} {c}"
        );
    }
    assert_ne!(latin, expected_family(os, han), "{what} {os:?} {han:?}");
}

/// 指定の家族が無いとき、「abc。」の欧文は「ABC」と同じ家族のまま、約物は地域の家族。
#[test]
fn latin_next_to_punctuation_keeps_its_family_when_the_family_is_missing() {
    for os in OSES {
        for (han, lang) in FORMS {
            let got = latin_with_punctuation(os, lang, "Nosuch", "", &[], false, "");
            assert_latin_stays_and_punctuation_follows(&got, os, han, "missing");
        }
    }
}

/// 指定の家族が太さで飛ばされるとき（`Yu Mincho` は 400 だけ）も同じ。
#[test]
fn latin_next_to_punctuation_keeps_its_family_when_the_weight_skips_the_family() {
    // macOS は、共通の表の欧文の家族が求める太さの面を持たない（太さの近い面を使う直しは別）ので、
    // ここでは見ない。
    for os in [Os::Unix, Os::Windows] {
        let weight = 700;
        // 試験の一覧で、求める太さの面を持つ漢字の家族は日本語の家族だけ（ほかの地域は 400 だけ。太さの
        // 近い面を使う直しは別）。
        {
            let (han, lang) = (HanForm::Ja, "ja");
            let got = latin_with_punctuation(
                os,
                lang,
                "Yu Mincho",
                &format!("font-weight:{weight}"),
                &[],
                false,
                "",
            );
            assert_latin_stays_and_punctuation_follows(&got, os, han, "weight");
        }
    }
}

/// 本の字体に太字が無く、太字の区間をシステムの字体に任せるときも同じ。
#[test]
fn latin_next_to_punctuation_keeps_its_family_when_the_book_font_has_no_bold() {
    for os in [Os::Unix, Os::Windows] {
        // 試験の一覧で、求める太さの面を持つ漢字の家族は日本語の家族だけ（ほかの地域は 400 だけ。太さの
        // 近い面を使う直しは別）。
        {
            let (han, lang) = (HanForm::Ja, "ja");
            let got = latin_with_punctuation(
                os,
                lang,
                ARABIC,
                "font-weight:bold",
                &[book_alias()],
                true,
                "p{font-family:Emb}",
            );
            assert_latin_stays_and_punctuation_follows(&got, os, han, "book");
        }
    }
}

/// 指定の家族が欧文も約物も持つときは、今のまま（指定の家族が先）。
#[test]
fn latin_next_to_punctuation_in_a_family_that_has_both_is_as_it_was() {
    for os in OSES {
        for (_, lang) in FORMS {
            let got = latin_with_punctuation(os, lang, "DejaVu Serif", "", &[], false, "");
            for c in ['A', 'B', 'a', 'b', '1', '。', '（'] {
                assert_eq!(
                    got.get(&c).map(String::as_str),
                    Some("DejaVu Serif"),
                    "{os:?} {lang} {c}"
                );
            }
        }
    }
}

// ---- 中国語・韓国語の本の単独の「ー」、長い語を分けた部分 ----

/// 単独の「ー」「゛」は片仮名の表（地域によらず日本の家族）で組まれる。中国語・韓国語の本でも同じ
/// （今の動きの固定。「ー、」のように約物が付けば地域の家族）。
#[test]
fn a_lone_prolonged_sound_mark_is_looked_up_in_the_katakana_table_in_every_region() {
    for os in OSES {
        for (_, lang) in FORMS {
            let book = book_of(&format!(
                "<html><body><p lang=\"{lang}\">本<span style=\"color:red\">ー</span>語<span style=\"color:red\">、ー</span></p></body></html>"
            ));
            let got = families_in(
                &book,
                os,
                "en-US",
                settings(WritingMode::Horizontal, ARABIC, None),
            );
            assert_eq!(
                got.get(&'ー').map(String::as_str),
                Some(expected_family(os, HanForm::Ja)),
                "{os:?} {lang}"
            );
        }
    }
}

/// 長い語を分けた部分が約物だけのとき、その部分は地域の家族で組まれる（欧文の字を含む部分は、共通の表の
/// 後ろ）。欧文 1,100 字、`、` 1,000 字、`。` 1,100 字が 1 つの語になり、3 つに分かれて、最後の部分
/// （`。` が先に現れる）は約物だけ。
#[test]
fn a_part_of_a_long_word_that_is_only_punctuation_follows_the_region() {
    let body = format!(
        "{}{}{}",
        "a".repeat(1100),
        "、".repeat(1000),
        "。".repeat(1100)
    );
    for os in OSES {
        for (han, lang) in FORMS {
            let book = book_of(&format!(
                "<html><body><p lang=\"{lang}\">{body}</p></body></html>"
            ));
            let got = families_in(
                &book,
                os,
                "en-US",
                settings(WritingMode::Horizontal, ARABIC, None),
            );
            assert_eq!(
                got.get(&'。').map(String::as_str),
                Some(expected_family(os, han)),
                "{os:?} {lang}"
            );
        }
    }
}
