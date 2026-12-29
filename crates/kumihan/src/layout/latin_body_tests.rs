//! 欧文の本の本文（総称の serif）と、本文が明朝のときの漢字・かな・ハングルの段。
//!
//! 合成の面はどれも漢字も欧文も持つので、段の順を見るテストは、頭になる面の中身を欧文だけの字体に
//! 差し替える。

use super::element_language_tests::book_of;
#[cfg(feature = "svg")]
use super::mincho_tests::add_file;
use super::mincho_tests::{all_mincho, faces, settings, system};
use crate::font_order::{candidates_cached, HanForm, MatchCache, Os, Request};
use crate::fonts::FontSystem;
use crate::Book;
use unicode_script::Script;

const OSES: [(Os, &str); 3] = [
    (Os::Unix, "Liberation Serif"),
    (Os::Windows, "Times New Roman"),
    (Os::Macos, "Times"),
];

const MINCHO: [(&str, u16); 4] = [
    ("SimSun", 400),
    ("Songti SC", 400),
    ("Noto Serif CJK SC", 400),
    ("MS Mincho", 400),
];

/// 日本の地域の明朝の家族。
const JA_MINCHO: [&str; 5] = [
    "Yu Mincho",
    "MS Mincho",
    "Hiragino Mincho ProN",
    "Noto Serif CJK JP",
    "Noto Serif JP",
];

fn ja_mincho(os: Os) -> &'static str {
    match os {
        Os::Windows => "Yu Mincho",
        Os::Macos => "Hiragino Mincho ProN",
        Os::Unix => "Noto Serif CJK JP",
    }
}

/// `family` の面の中身を、`A B C a b c 0-3` と少しの漢字・かなだけの字体にする。
pub(super) fn latin_only(fs: &mut FontSystem, families: &[&str]) {
    let latin: std::sync::Arc<dyn AsRef<[u8]> + Send + Sync> =
        std::sync::Arc::new(include_bytes!("../../tests/fonts/HayateTestHinted.ttf").to_vec());
    let ids: Vec<fontdb::ID> = fs
        .db()
        .faces()
        .filter(|f| {
            f.families
                .iter()
                .any(|(name, _)| families.contains(&name.as_str()))
        })
        .map(|f| f.id)
        .collect();
    assert!(!ids.is_empty(), "{families:?}");
    for id in ids {
        let mut info = fs.db().face(id).expect("面がある").clone();
        info.source = fontdb::Source::Binary(latin.clone());
        info.index = 0;
        fs.db_mut().remove_face(id);
        fs.db_mut().push_face_info(info);
    }
}

/// 3 つの OS の総称の serif と明朝を持つ一覧。本文の頭になる欧文の面（総称の serif など）は欧文だけ。
pub(super) fn latin_system(os: Os, serif: &str) -> FontSystem {
    let mut added: Vec<(&str, u16)> = vec![(serif, 400)];
    if os == Os::Windows {
        added.push(("MingLiU_HKSCS", 400));
    }
    let mut fs = system(os, "ja", &[], &added);
    crate::fonts::resolve_generic_families(fs.db_mut(), os);
    latin_only(&mut fs, &[serif, "Open Sans", "DejaVu Serif"]);
    fs
}

pub(super) fn in_language(language: &str, body: &str) -> Book {
    let mut book = book_of(&format!("<html><body>{body}</body></html>"));
    book.metadata.language = Some(language.into());
    book
}

/// 本文の大半が欧文の、漢字・かな・全角の約物を少し持つ英語の本。
fn english(style: &str) -> Book {
    in_language(
        "en",
        &format!("<p style='{style}'>abcabcabcabcabcabcabcabcabcabcabcabc 本か。</p>"),
    )
}

#[test]
fn the_body_of_a_latin_book_is_the_generic_serif_and_its_cjk_is_mincho() {
    for (os, serif) in OSES {
        for setting in ["serif", "Nosuch", "", "Nosuch, serif"] {
            let got = faces(
                &mut latin_system(os, serif),
                &english(""),
                &settings(setting),
            );
            let what = format!("{os:?} {setting:?}");
            assert_eq!(got[&'a'], format!("{serif}/400"), "{what}");
            for c in ['本', 'か', '。'] {
                assert_eq!(got[&c], format!("{}/400", ja_mincho(os)), "{what} {c}");
            }
        }
    }
}

#[test]
fn a_book_that_is_not_latin_keeps_its_mincho_body() {
    for (os, serif) in OSES {
        for language in ["ja", "en"] {
            let mut book = in_language(language, "<p>abc 本か。日本語の本文</p>");
            if language == "ja" {
                book.metadata.languages = vec!["en".into()];
            }
            let got = faces(&mut latin_system(os, serif), &book, &settings("serif"));
            assert_eq!(
                got[&'a'],
                format!("{}/400", ja_mincho(os)),
                "{os:?} {language}"
            );
        }
    }
}

#[test]
fn an_app_family_and_the_other_generics_are_honored_in_a_latin_book() {
    let (os, serif) = OSES[0];
    let got = |setting: &str| {
        faces(
            &mut latin_system(os, serif),
            &english(""),
            &settings(setting),
        )
    };
    assert_eq!(got("DejaVu Sans")[&'a'], "DejaVu Sans/400");
    let sans = got("sans-serif");
    assert_eq!(sans[&'a'], "Open Sans/400");
    assert!(!sans[&'本'].contains("Serif CJK"), "{sans:?}");
    let mono = got("monospace");
    assert_eq!(mono[&'a'], "Noto Sans Mono/400");
    assert!(!mono[&'本'].contains("Serif CJK"), "{mono:?}");
}

/// CSS の並びの最初の総称が、明朝の段を使うかを決める。
#[test]
fn the_first_generic_of_the_css_list_decides_the_mincho_stage() {
    let (os, serif) = OSES[0];
    let mincho = format!("{}/400", ja_mincho(os));
    let kanji = |style: &str, setting: &str| {
        faces(
            &mut latin_system(os, serif),
            &english(style),
            &settings(setting),
        )[&'本']
            .clone()
    };
    // CSS の家族を使う字は、CSS の総称で決まる。
    assert_eq!(
        kanji("font-family: DejaVu Serif, serif", "sans-serif"),
        mincho
    );
    // 本文の家族で描く字は、設定で決まる。
    assert_ne!(kanji("font-family: Nosuch, serif", "sans-serif"), mincho);
    assert_ne!(kanji("font-family: serif", "DejaVu Serif"), mincho);
    assert_eq!(kanji("font-family: serif", "DejaVu Serif, serif"), mincho);
    for style in [
        "font-family: sans-serif",
        "font-family: Nosuch, sans-serif, serif",
        "font-family: monospace",
        "font-family: cursive",
        "font-family: fantasy",
    ] {
        assert_ne!(kanji(style, "serif"), mincho, "{style}");
    }
    // 総称の無い並びは、本文の設定で決まる。
    assert_eq!(kanji("font-family: Nosuch", "Nosuch, serif"), mincho);
    assert_ne!(
        kanji("font-family: Nosuch", "DejaVu Sans, sans-serif"),
        mincho
    );
    assert_ne!(kanji("font-family: DejaVu Serif", "Open Sans"), mincho);
}

/// 指定した名前の家族の、2 番目以降の名指しは引かない（今の制限）。漢字は明朝の段で引く。
#[test]
fn a_later_named_family_of_a_css_list_is_not_searched_for_kanji() {
    let (os, serif) = OSES[0];
    let got = faces(
        &mut latin_system(os, serif),
        &english(&format!("font-family: {serif}, DejaVu Sans, serif")),
        &settings("serif"),
    );
    assert_eq!(got[&'本'], format!("{}/400", ja_mincho(os)));
}

#[test]
fn without_a_generic_serif_a_latin_book_uses_the_mincho() {
    let mut fs = system(Os::Unix, "ja", &["DejaVu Serif"], &[]);
    crate::fonts::resolve_generic_families(fs.db_mut(), Os::Unix);
    let got = faces(&mut fs, &english(""), &settings("serif"));
    assert_eq!(got[&'a'], "Noto Serif CJK JP/400");
}

/// 明朝も総称の serif も無い機械では、言語を書いていない本は日本語の本と同じ面になる。
#[test]
fn without_a_mincho_a_book_with_no_language_is_drawn_like_a_japanese_book() {
    let draw = |language: Option<&str>| {
        let mut fs = system(Os::Unix, "ja", &["DejaVu Serif", "Noto Serif CJK JP"], &[]);
        let mut book = book_of("<html><body><p>abc 本か。</p></body></html>");
        book.metadata.language = language.map(str::to_string);
        faces(&mut fs, &book, &settings("serif"))
    };
    assert_eq!(draw(None), draw(Some("ja")));
}

/// ルビのかなも明朝の段を通る。要素の `lang` は旗を変えない。
#[test]
fn ruby_text_and_elements_with_a_language_use_the_mincho_stage() {
    let (os, serif) = OSES[0];
    let book = in_language(
        "en",
        "<p>abcabcabcabcabcabcabcabcabcabc<span lang='ja'>本</span>\
         <ruby>A<rt>か</rt></ruby></p>",
    );
    let mut fs = latin_system(os, serif);
    let outcome = super::layout_chapter(&mut fs, &book, 0, &settings("serif"), &[]);
    let used: std::collections::HashSet<String> = outcome
        .pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|item| match item {
            crate::display::DisplayItem::Glyph(glyph) => Some(
                fs.db().face(glyph.font_id.0).expect("面がある").families[0]
                    .0
                    .clone(),
            ),
            _ => None,
        })
        .collect();
    let expected: std::collections::HashSet<String> =
        [serif, ja_mincho(os)].map(str::to_string).into();
    assert_eq!(used, expected);
}

/// 指定の家族が無い語（頭の面が無い）。本の地域（OS の日本）の明朝が無く、要素の `lang` の地域の
/// 明朝だけがある。
fn headless(
    os: Os,
    mincho: bool,
    common_punctuation: bool,
) -> std::collections::HashMap<char, String> {
    let mut added: Vec<(&str, u16)> = if mincho {
        MINCHO[..3].to_vec()
    } else {
        Vec::new()
    };
    // macOS の共通の表の欧文の家族は、合成の一覧に無い。
    if os == Os::Macos {
        added.push((".SF NS", 400));
    }
    let mut without = JA_MINCHO.to_vec();
    if !mincho {
        without.extend(MINCHO.iter().map(|(name, _)| *name));
    }
    let mut fs = system(os, "en-US", &without, &added);
    if !common_punctuation {
        latin_only(&mut fs, os.common());
    }
    let xhtml = "<html><body><p lang='zh-CN'><span style='color:red'>ABC</span>本\
                 <span style='color:red'>abc。</span>本<span style='color:red'>c…</span>語\
                 </p></body></html>";
    faces(&mut fs, &book_of(xhtml), &settings("Nosuch"))
}

#[test]
fn without_a_head_face_latin_letters_do_not_change_with_the_punctuation_beside_them() {
    for (os, mincho, gothic) in [
        (Os::Unix, "Noto Serif CJK SC/400", "Noto Sans CJK SC/400"),
        (Os::Windows, "SimSun/400", "Microsoft YaHei UI/400"),
        (Os::Macos, "Songti SC/400", "Hiragino Sans GB/400"),
    ] {
        for has_mincho in [true, false] {
            let got = headless(os, has_mincho, false);
            let what = format!("{os:?} {has_mincho}");
            for c in ['a', 'b', 'c'] {
                assert_eq!(got[&c], got[&'A'], "{what} {c}");
            }
            // 「。」は共通の表の面が持たないので、地域の表より先に明朝。漢字だけの語は明朝。
            if has_mincho {
                assert_eq!(got[&'。'], mincho, "{what}");
                assert_eq!(got[&'本'], mincho, "{what}");
            } else {
                assert!(
                    !got[&'。'].contains(&mincho[..mincho.len() - 4]),
                    "{what} {got:?}"
                );
                assert_eq!(got[&'。'] == gothic, got[&'本'] == gothic, "{what} {got:?}");
            }
            // 共通の表の面が持つ約物は、その面のまま。
            let got = headless(os, has_mincho, true);
            assert_eq!(got[&'。'], got[&'A'], "{what}");
            assert_eq!(got[&'…'], got[&'A'], "{what}");
        }
    }
}

/// 明朝の段の順。指定の家族（漢字の無い `Nosuch`）のあと、表のゴシックより先に、語の文字種の地域の明朝。
fn families_of(
    os: Os,
    han: HanForm,
    request: &Request<'_>,
    scripts: &[Script],
    cache: &mut MatchCache,
    db: &fontdb::Database,
) -> Vec<String> {
    let order = candidates_cached(cache, db, os, &[], han, request, scripts, "本");
    order
        .to_vec()
        .iter()
        .map(|&id| db.face(id).expect("面がある").families[0].0.clone())
        .collect()
}

fn request(family: &str, mincho: bool, monospace: bool) -> Request<'_> {
    Request {
        family: fontdb::Family::Name(family),
        weight: fontdb::Weight(400),
        stretch: fontdb::Stretch::Normal,
        style: fontdb::Style::Normal,
        monospace,
        mincho,
    }
}

#[test]
fn the_mincho_stage_follows_the_script_of_the_word() {
    for os in [Os::Unix, Os::Windows, Os::Macos] {
        let fs = all_mincho(os, "ja");
        for han in [
            HanForm::Ja,
            HanForm::Ko,
            HanForm::Sc,
            HanForm::Tc,
            HanForm::Hk,
        ] {
            for (script, region) in [
                (Script::Han, han),
                (Script::Bopomofo, han),
                (Script::Hiragana, HanForm::Ja),
                (Script::Katakana, HanForm::Ja),
                (Script::Hangul, HanForm::Ko),
            ] {
                let got = families_of(
                    os,
                    han,
                    &request("Nosuch", true, false),
                    &[script],
                    &mut MatchCache::default(),
                    fs.db(),
                );
                let expected: Vec<&str> = crate::font_order::mincho(os, region).collect();
                assert_eq!(
                    got[..expected.len()],
                    expected[..],
                    "{os:?} {han:?} {script:?}"
                );
            }
        }
    }
}

/// 旗の有無は、覚えで混ざらない。等幅の道では旗が効かない。明朝に太字が無ければ、表の太字が先。
#[test]
fn the_mincho_flag_is_part_of_the_request() {
    let os = Os::Unix;
    let fs = all_mincho(os, "ja");
    let scripts = [Script::Han];
    let fresh = |request: &Request<'_>| {
        families_of(
            os,
            HanForm::Ja,
            request,
            &scripts,
            &mut MatchCache::default(),
            fs.db(),
        )
    };
    let mut cache = MatchCache::default();
    for mincho in [true, false, true, false] {
        let r = request("Nosuch", mincho, false);
        let got = families_of(os, HanForm::Ja, &r, &scripts, &mut cache, fs.db());
        assert_eq!(got, fresh(&r), "{mincho}");
    }
    assert_ne!(
        fresh(&request("Nosuch", true, false)),
        fresh(&request("Nosuch", false, false))
    );
    assert_eq!(
        fresh(&request("Noto Sans Mono", true, true)),
        fresh(&request("Noto Sans Mono", false, true))
    );
    let bold = Request {
        weight: fontdb::Weight(700),
        ..request("Nosuch", true, false)
    };
    assert_eq!(fresh(&bold)[0], "Noto Sans CJK JP");
}

/// 本の字体（欧文だけ）を名指しした字の漢字は、明朝の段で引く。
#[test]
fn kanji_missing_from_an_embedded_latin_font_is_drawn_with_the_mincho() {
    let (os, serif) = OSES[0];
    let mut fs = latin_system(os, serif);
    let template = fs.db().faces().next().expect("面がある").clone();
    let mut info = template;
    info.source = fontdb::Source::Binary(std::sync::Arc::new(
        include_bytes!("../../tests/fonts/HayateTestHinted.ttf").to_vec(),
    ));
    info.families = vec![("Emb".to_string(), fontdb::Language::English_UnitedStates)];
    info.weight = fontdb::Weight(400);
    info.style = fontdb::Style::Normal;
    fs.db_mut().push_face_info(info);
    let got = faces(&mut fs, &english("font-family: Emb"), &settings("serif"));
    assert_eq!(got[&'a'], "Emb/400");
    assert_eq!(got[&'本'], format!("{}/400", ja_mincho(os)));
}

/// 欧文の本の SVG: 設定が `serif` でも、入っていない名前でも空でも、総称の serif が写り、家族を書いていない字の
/// 行き先になる。漢字の代わりの面は足す。写った面は、ファイルの中の名前で見分ける。
#[cfg(feature = "svg")]
#[test]
fn svg_of_a_latin_book_copies_the_generic_serif() {
    const LATIN: &str = "HayateTestHebrew";
    const FALLBACK: &str = "HayateTestSerif";
    for (os, serif) in OSES {
        for setting in [
            "serif",
            "Nosuch",
            "",
            "cursive",
            "fantasy",
            "Nosuch, cursive",
        ] {
            let mut db = fontdb::Database::new();
            add_file(&mut db, serif, "rtl/HayateTestHebrew.ttf");
            add_file(&mut db, "MS Gothic", "HayateTestSerif.ttf");
            db.set_serif_family(serif);
            let mut fs = crate::fonts::new_font_system("ja".to_string(), db).with_os(os);
            let mut shaper = super::shaper::Shaper::new(&mut fs)
                .with_body_family(setting)
                .with_latin(true);
            let body = shaper.svg_body();
            assert_eq!(body, Some((serif.to_string(), false)), "{os:?} {setting:?}");
            let wanted: std::collections::HashSet<String> =
                super::svg_setting_families(setting, shaper.svg_serif(), false).collect();
            let svg = super::svg::build_svg_font_db(
                shaper.fs,
                &[],
                &wanted,
                false,
                false,
                body.as_ref()
                    .map(|(name, covers_cjk)| super::svg::SvgPreferred {
                        name,
                        covers_cjk: *covers_cjk,
                    }),
                None,
                &Default::default(),
            );
            let mut copied: Vec<String> =
                svg.faces().map(|face| face.families[0].0.clone()).collect();
            copied.sort();
            assert_eq!(copied, [LATIN, FALLBACK], "{os:?} {setting:?}");
            assert_eq!(
                svg.family_name(&resvg::usvg::fontdb::Family::Serif),
                LATIN,
                "{os:?} {setting:?}"
            );
        }
    }
}

/// 欧文の本の太字は、総称の serif の太字と明朝の太字。明朝に太字が無ければ、表のゴシックの太字。
#[test]
fn bold_text_of_a_latin_book_uses_the_bold_faces() {
    let (os, serif) = OSES[0];
    for bold_mincho in [true, false] {
        let mut fs = latin_system(os, serif);
        let template = fs.db().faces().next().expect("面がある").clone();
        for family in [Some(serif), bold_mincho.then(|| ja_mincho(os))]
            .into_iter()
            .flatten()
        {
            let mut info = template.clone();
            info.families = vec![(family.to_string(), fontdb::Language::English_UnitedStates)];
            info.weight = fontdb::Weight(700);
            info.style = fontdb::Style::Normal;
            fs.db_mut().push_face_info(info);
        }
        latin_only(&mut fs, &[serif]);
        let got = faces(&mut fs, &english("font-weight: bold"), &settings("serif"));
        assert_eq!(got[&'a'], format!("{serif}/700"), "{bold_mincho}");
        if bold_mincho {
            assert_eq!(got[&'本'], format!("{}/700", ja_mincho(os)));
        } else {
            assert_eq!(got[&'本'], "Noto Sans CJK JP/700");
        }
    }
}

#[test]
fn a_vertical_latin_book_has_the_same_faces() {
    for (os, serif) in OSES {
        let vertical = crate::LayoutSettings {
            writing_mode: Some(crate::WritingMode::Vertical),
            ..settings("serif")
        };
        let got = faces(&mut latin_system(os, serif), &english(""), &vertical);
        assert_eq!(got[&'a'], format!("{serif}/400"), "{os:?}");
        for c in ['本', 'か', '。'] {
            assert_eq!(got[&c], format!("{}/400", ja_mincho(os)), "{os:?} {c}");
        }
    }
}

/// 設定・CSS・本の言語の組み合わせごとの、欧文と漢字の調子。`M` は明朝、`G` は表のゴシックか指定の
/// ゴシック、`S`・`N` は総称の serif・sans-serif の欧文の家族、`L` は指定の欧文の家族、`E` は本の字体。
/// 組は「欧文 漢字」で、CSS の列は左から、なし、`serif`、`sans-serif`、欧文 + `serif`、欧文 +
/// `sans-serif`、入っていない名前 + `serif`、入っていない名前だけ、本の字体だけ。
const TONE_CSS: [&str; 8] = [
    "",
    "font-family: serif",
    "font-family: sans-serif",
    "font-family: Georgia, serif",
    "font-family: Georgia, sans-serif",
    "font-family: Nosuch, serif",
    "font-family: Nosuch",
    "font-family: BookFace",
];

/// 行は、設定が `serif`、`sans-serif`、ゴシックの名前、欧文の名前、入っていない名前、空。
const JAPANESE_TONES: [&str; 6] = [
    "MM MM NG LM LG MM MM EM",
    "NG NG NG LM LG NG NG EG",
    "GG GG NG LM LG GG GG EG",
    "LG LG NG LM LG LG LG EG",
    "MM MM NG LM LG MM MM EM",
    "MM MM NG LM LG MM MM EM",
];

const LATIN_TONES: [&str; 6] = [
    "SM SM NG LM LG SM SM EM",
    "NG NG NG LM LG NG NG EG",
    "GG GG NG LM LG GG GG EG",
    "LG LG NG LM LG LG LG EG",
    "SM SM NG LM LG SM SM EM",
    "SM SM NG LM LG SM SM EM",
];

#[test]
fn the_tones_of_latin_and_kanji_for_each_setting_and_style_sheet() {
    let mut wrong = Vec::new();
    for (os, serif) in OSES {
        let (sans, gothic) = match os {
            Os::Unix => ("Open Sans", "Noto Sans CJK JP"),
            Os::Windows => ("Arial", "Yu Gothic"),
            Os::Macos => ("Helvetica", "Hiragino Sans"),
        };
        let settings_list = ["serif", "sans-serif", gothic, "Georgia", "Nosuch", ""];
        for (language, table) in [("ja", JAPANESE_TONES), ("en", LATIN_TONES)] {
            for (setting, row) in settings_list.iter().zip(table) {
                let got: Vec<String> = TONE_CSS
                    .iter()
                    .map(|style| {
                        let mut fs = tone_system(os, serif, sans, gothic);
                        let book = in_language(
                            language,
                            &format!("<p style='{style}'>abcabcabcabcabcabcabcabcabc 本か。</p>"),
                        );
                        let chars = faces_with_book_font(&mut fs, &book, &settings(setting));
                        let tone = |c: char| {
                            let family = chars[&c].split('/').next().expect("家族");
                            match family {
                                "Emb" => 'E',
                                "Georgia" => 'L',
                                _ if family == serif => 'S',
                                _ if family == sans => 'N',
                                _ if family.contains("Mincho")
                                    || family.contains("Serif CJK")
                                    || family.contains("Songti") =>
                                {
                                    'M'
                                }
                                _ => 'G',
                            }
                        };
                        assert_eq!(tone('か'), tone('本'), "{os:?} {setting:?} {style}");
                        assert_eq!(tone('。'), tone('本'), "{os:?} {setting:?} {style}");
                        format!("{}{}", tone('a'), tone('本'))
                    })
                    .collect();
                if got.join(" ") != row {
                    wrong.push(format!("{os:?} {language} {setting:?}: {}", got.join(" ")));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// 総称の serif・sans-serif の家族と `Georgia`・本の字体 `Emb` は欧文だけにした、3 つの OS の一覧。
fn tone_system(os: Os, serif: &str, sans: &str, gothic: &str) -> FontSystem {
    let mut added: Vec<(&str, u16)> =
        vec![(serif, 400), (sans, 400), ("Georgia", 400), ("Emb", 400)];
    if os == Os::Windows {
        added.push(("MingLiU_HKSCS", 400));
    }
    let mut fs = system(os, "ja", &[], &added);
    if !fs.db().faces().any(|f| f.families[0].0 == gothic) {
        let mut info = fs.db().faces().next().expect("面がある").clone();
        info.families = vec![(gothic.to_string(), fontdb::Language::English_UnitedStates)];
        info.weight = fontdb::Weight(400);
        fs.db_mut().push_face_info(info);
    }
    crate::fonts::resolve_generic_families(fs.db_mut(), os);
    latin_only(&mut fs, &[serif, sans, "Georgia", "Emb", "DejaVu Serif"]);
    fs
}

/// `faces` と同じで、CSS の `BookFace` を本の字体 `Emb` にする。
fn faces_with_book_font(
    fs: &mut FontSystem,
    book: &Book,
    settings: &crate::LayoutSettings,
) -> std::collections::HashMap<char, String> {
    let plain: Vec<char> = crate::html::parse_chapter(&book.chapters[0].xhtml, "c.xhtml")
        .plain_text
        .chars()
        .collect();
    let aliases = [crate::FontAlias {
        family: "bookface".into(),
        weight: 400,
        weight_max: 400,
        italic: false,
        actual: "Emb".into(),
        unicode_ranges: Default::default(),
        lazy: false,
        declared: Vec::new(),
    }];
    let outcome = super::layout_chapter(fs, book, 0, settings, &aliases);
    let mut out = std::collections::HashMap::new();
    for item in outcome.pages.iter().flat_map(|page| &page.items) {
        let crate::display::DisplayItem::Glyph(glyph) = item else {
            continue;
        };
        let face = fs.db().face(glyph.font_id.0).expect("面がある");
        out.entry(plain[glyph.char_offset as usize])
            .or_insert_with(|| format!("{}/{}", face.families[0].0, face.weight.0));
    }
    out
}
