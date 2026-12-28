//! `LayoutSettings::generic_families`: アプリが選んだ総称の家族。

use std::collections::BTreeMap;

use super::latin_body_tests::{in_language, latin_only, latin_system};
use super::mincho_tests::{faces, settings};
use crate::font_order::Os;
use crate::fonts::FontSystem;
use crate::{Book, DisplayItem, Engine, GenericFamily, LayoutSettings};

const OSES: [(Os, &str, &str); 3] = [
    (Os::Unix, "Liberation Serif", "Noto Serif CJK JP"),
    (Os::Windows, "Times New Roman", "Yu Mincho"),
    (Os::Macos, "Times", "Hiragino Mincho ProN"),
];

const GENERICS: [(GenericFamily, &str); 5] = [
    (GenericFamily::Serif, "serif"),
    (GenericFamily::SansSerif, "sans-serif"),
    (GenericFamily::Monospace, "monospace"),
    (GenericFamily::Cursive, "cursive"),
    (GenericFamily::Fantasy, "fantasy"),
];

fn chosen(generic: GenericFamily, names: &[&str]) -> BTreeMap<GenericFamily, Vec<String>> {
    [(
        generic,
        names.iter().map(|name| (*name).to_string()).collect(),
    )]
    .into()
}

/// 欧文だけの `AppFace` を足した一覧。`book` なら本の字体の印を付ける。
fn system_with_app_face(os: Os, serif: &str, book: bool) -> FontSystem {
    let mut fs = latin_system(os, serif);
    let mut info = fs.db().faces().next().expect("面がある").clone();
    let english = fontdb::Language::English_UnitedStates;
    info.families = vec![("AppFace".to_string(), english)];
    if book {
        info.families
            .push((crate::fonts::BOOK_FAMILY_MARKER.to_string(), english));
    }
    info.weight = fontdb::Weight(400);
    info.style = fontdb::Style::Normal;
    fs.db_mut().push_face_info(info);
    latin_only(&mut fs, &["AppFace"]);
    fs
}

fn text(language: &str, style: &str) -> Book {
    in_language(
        language,
        &format!("<p style='{style}'>abcabcabcabcabcabcabcabcabcabcabcabc 本か。</p>"),
    )
}

fn face_of_a(
    os: Os,
    serif: &str,
    book: &Book,
    setting: &str,
    generic_families: BTreeMap<GenericFamily, Vec<String>>,
) -> std::collections::HashMap<char, String> {
    let settings = LayoutSettings {
        generic_families,
        ..settings(setting)
    };
    faces(&mut system_with_app_face(os, serif, false), book, &settings)
}

/// 総称 5 つを、本文の設定と CSS のそれぞれで、欧文の本と日本語の本で指定する。`Serif` は、漢字を使う本の
/// 本文の明朝を変えない。`cursive` と `fantasy` は、選んでいなければ総称の serif の家族。
#[test]
fn an_app_family_stands_for_its_generic_in_the_body_and_in_style_sheets() {
    for (os, serif, mincho) in OSES {
        for (generic, _) in GENERICS {
            for (other, keyword) in GENERICS {
                for language in ["en", "ja"] {
                    for (setting, style) in [
                        (keyword, String::new()),
                        ("serif", format!("font-family: {keyword}")),
                    ] {
                        let got = face_of_a(
                            os,
                            serif,
                            &text(language, &style),
                            setting,
                            chosen(generic, &["AppFace"]),
                        );
                        let japanese_body = language == "ja" && other == GenericFamily::Serif;
                        let through_serif = generic == GenericFamily::Serif
                            && matches!(other, GenericFamily::Cursive | GenericFamily::Fantasy);
                        let expected = !japanese_body && (generic == other || through_serif);
                        let what =
                            format!("{os:?} {generic:?} {language} setting={setting} css={style}");
                        assert_eq!(got[&'a'] == "AppFace/400", expected, "{what}: {got:?}");
                        if japanese_body {
                            assert_eq!(got[&'a'], format!("{mincho}/400"), "{what}");
                        }
                        // 本文の明朝を求める組では、漢字は明朝のまま。
                        if other == GenericFamily::Serif {
                            assert_eq!(got[&'本'], format!("{mincho}/400"), "{what}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn the_first_installed_name_is_used_without_regard_to_letter_case() {
    let (os, serif, _) = OSES[0];
    let a = |names: &[&str]| {
        face_of_a(
            os,
            serif,
            &text("en", ""),
            "serif",
            chosen(GenericFamily::Serif, names),
        )[&'a']
            .clone()
    };
    assert_eq!(a(&["Nosuch", "appface", serif]), "AppFace/400");
    assert_eq!(a(&[serif, "AppFace"]), format!("{serif}/400"));
}

/// 入っている名前が無い並びと空の並びは、指定しないのと同じ。
#[test]
fn a_list_with_no_installed_name_changes_nothing() {
    for (os, serif, _) in OSES {
        for (generic, keyword) in GENERICS {
            let book = text("en", &format!("font-family: {keyword}"));
            let plain = face_of_a(os, serif, &book, "serif", BTreeMap::new());
            for names in [&["Nosuch", "Also Nosuch"][..], &[], &[""]] {
                let got = face_of_a(os, serif, &book, "serif", chosen(generic, names));
                assert_eq!(got, plain, "{os:?} {generic:?} {names:?}");
            }
        }
    }
}

/// 本の字体の家族の名前は、アプリの並びでは引かない。
#[test]
fn a_book_font_is_not_chosen_by_its_family_name() {
    let (os, serif, _) = OSES[0];
    let book = text("en", "");
    let plain = faces(
        &mut system_with_app_face(os, serif, true),
        &book,
        &settings("serif"),
    );
    let named = faces(
        &mut system_with_app_face(os, serif, true),
        &book,
        &LayoutSettings {
            generic_families: chosen(GenericFamily::Serif, &["AppFace"]),
            ..settings("serif")
        },
    );
    assert_eq!(named, plain);
    assert_eq!(named[&'a'], format!("{serif}/400"));
}

/// SVG の字体の一覧の総称も、アプリの家族を指す。`fantasy` は、選んでいるときだけ設定の語を `fantasy` のまま写す。
#[cfg(feature = "svg")]
#[test]
fn svg_generics_stand_for_the_app_families() {
    use resvg::usvg::fontdb::Family as SvgFamily;
    const APP: &str = "HayateTestHebrew";
    for (generic, keyword) in GENERICS {
        let mut db = fontdb::Database::new();
        super::mincho_tests::add_file(&mut db, APP, "rtl/HayateTestHebrew.ttf");
        super::mincho_tests::add_file(&mut db, "MS Gothic", "HayateTestSerif.ttf");
        let mut fs = crate::fonts::new_font_system("ja".to_string(), db);
        let chosen = chosen(generic, &[APP]);
        let shaper = super::shaper::Shaper::new(&mut fs).with_generic_families(&chosen);
        let fantasy = shaper.chose_generic(GenericFamily::Fantasy);
        assert_eq!(fantasy, generic == GenericFamily::Fantasy);
        let wanted: std::collections::HashSet<String> = [keyword.to_string()].into();
        let generics = shaper.chosen_generics().clone();
        let svg = super::svg::build_svg_font_db(
            shaper.fs,
            &[],
            &wanted,
            false,
            false,
            None,
            None,
            &generics,
        );
        let family = match generic {
            GenericFamily::Serif => SvgFamily::Serif,
            GenericFamily::SansSerif => SvgFamily::SansSerif,
            GenericFamily::Monospace => SvgFamily::Monospace,
            GenericFamily::Cursive => SvgFamily::Cursive,
            GenericFamily::Fantasy => SvgFamily::Fantasy,
            // SVG の中の文字は、式の字体の総称を使わない。
            GenericFamily::Math => continue,
        };
        assert_eq!(svg.family_name(&family), APP, "{generic:?}");
        assert!(
            svg.faces().any(|face| face.families[0].0 == APP),
            "{generic:?}"
        );
    }
    let written =
        |fantasy| super::svg_setting_families("fantasy", None, fantasy).collect::<Vec<_>>();
    assert_eq!(written(true), ["fantasy"]);
    assert_eq!(written(false), ["cursive"]);
}

/// 組んだ字が使った家族。
fn used(engine: &Engine, book: &Book, settings: &LayoutSettings) -> Vec<String> {
    let layout = engine
        .session(book.clone())
        .expect("session")
        .layout(settings)
        .expect("layout");
    let state = engine.fonts.lock();
    let mut families: Vec<String> = layout
        .pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|item| match item {
            DisplayItem::Glyph(glyph) => Some(
                state
                    .system
                    .db()
                    .face(glyph.font_id.0)
                    .expect("面がある")
                    .families[0]
                    .0
                    .clone(),
            ),
            _ => None,
        })
        .collect();
    families.sort();
    families.dedup();
    families
}

fn abc() -> Book {
    super::element_language_tests::book_of(
        "<html><body><p style='font-family: monospace'>abc</p></body></html>",
    )
}

fn monospace(names: &[&str]) -> LayoutSettings {
    LayoutSettings {
        generic_families: chosen(GenericFamily::Monospace, names),
        ..LayoutSettings::default()
    }
}

const LATER: &[u8] = include_bytes!("../../tests/fonts/HayateTestHinted.ttf");

/// 後から読み込んだ字体も、次の組版から名前で引ける。
#[test]
fn a_font_loaded_later_is_found_by_the_next_layout() {
    let mut engine = Engine::builder().system_fonts(false).build();
    let settings = monospace(&["HayateTestHinted"]);
    assert_eq!(used(&engine, &abc(), &settings), ["HayateTestSerif"]);
    engine.load_user_font_bytes(LATER).expect("読み込める");
    assert_eq!(used(&engine, &abc(), &settings), ["HayateTestHinted"]);
}

/// 同じ `Engine` で、設定の違う組版を続けて、また同時に行っても、混ざらない。
#[test]
fn layouts_of_one_engine_keep_their_own_families() {
    let mut engine = Engine::builder().system_fonts(false).build();
    engine.load_user_font_bytes(LATER).expect("読み込める");
    let book = abc();
    let cases = [
        (monospace(&["HayateTestHinted"]), "HayateTestHinted"),
        (monospace(&["HayateTestSerif"]), "HayateTestSerif"),
    ];
    for _ in 0..2 {
        for (settings, family) in &cases {
            assert_eq!(used(&engine, &book, settings), [*family]);
        }
    }
    std::thread::scope(|scope| {
        for (settings, family) in cases.iter().cycle().take(8) {
            let (engine, book) = (&engine, &book);
            scope.spawn(move || {
                for _ in 0..5 {
                    assert_eq!(used(engine, book, settings), [*family]);
                }
            });
        }
    });
}

#[test]
fn lists_that_are_too_long_are_refused() {
    let validate = |names: Vec<String>| {
        LayoutSettings {
            generic_families: [(GenericFamily::Cursive, names)].into(),
            ..LayoutSettings::default()
        }
        .validate()
    };
    validate(vec!["a".repeat(1024); 32]).expect("上限まで");
    for names in [vec!["a".into(); 33], vec!["a".repeat(1025)]] {
        let error = validate(names).expect_err("上限を超える");
        assert_eq!(error.kind(), crate::ErrorKind::InvalidInput);
    }
}

#[test]
fn an_entry_is_one_family_name() {
    let validate = |name: &str| {
        LayoutSettings {
            generic_families: [(GenericFamily::Serif, vec![name.to_string()])].into(),
            ..LayoutSettings::default()
        }
        .validate()
    };
    for name in ["A, B", "'AppFace'", "\"AppFace\"", " 'AppFace' "] {
        let error = validate(name).expect_err(name);
        assert_eq!(error.kind(), crate::ErrorKind::InvalidInput);
        assert!(
            error.to_string().contains("one family name per entry"),
            "{error}"
        );
    }
    for name in ["", "  ", "'", "O'Hara", " AppFace "] {
        validate(name).expect(name);
    }
}

/// 前後の空白は除いて引き、空の名前は飛ばす。
#[test]
fn blanks_around_a_name_are_ignored_and_blank_names_are_skipped() {
    let (os, serif, _) = OSES[0];
    let mut fs = system_with_app_face(os, serif, false);
    let got = faces(
        &mut fs,
        &text("en", ""),
        &LayoutSettings {
            generic_families: chosen(GenericFamily::Serif, &["", "  ", " AppFace "]),
            ..settings("serif")
        },
    );
    assert_eq!(got[&'a'], "AppFace/400");
}

/// 上限いっぱいの入っていない名前でも、入っていない名前 1 つと同じ字になる。
#[test]
fn a_full_list_of_missing_names_changes_nothing() {
    let (os, serif, _) = OSES[0];
    let names: Vec<String> = (0..32).map(|i| format!("Missing {i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut fs = system_with_app_face(os, serif, false);
    let plain = faces(&mut fs, &text("en", ""), &settings("serif"));
    let mut chosen_all = BTreeMap::new();
    for generic in GenericFamily::ALL {
        chosen_all.extend(chosen(generic, &names));
    }
    let got = faces(
        &mut fs,
        &text("en", ""),
        &LayoutSettings {
            generic_families: chosen_all,
            ..settings("serif")
        },
    );
    assert_eq!(got, plain);
}

/// OS の総称の serif が入っていなくても、アプリの `Serif` があれば、欧文の本の本文はその家族。
#[test]
fn the_app_serif_is_used_where_the_generic_serif_of_the_system_is_missing() {
    let mut fs =
        super::mincho_tests::system(Os::Unix, "ja", &["DejaVu Serif"], &[("AppFace", 400)]);
    crate::fonts::resolve_generic_families(fs.db_mut(), Os::Unix);
    latin_only(&mut fs, &["AppFace"]);
    let got = faces(
        &mut fs,
        &text("en", ""),
        &LayoutSettings {
            generic_families: chosen(GenericFamily::Serif, &["AppFace"]),
            ..settings("serif")
        },
    );
    assert_eq!(got[&'a'], "AppFace/400");
    assert_eq!(got[&'本'], "Noto Serif CJK JP/400");
}
