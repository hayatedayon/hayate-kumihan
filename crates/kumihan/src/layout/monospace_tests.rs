//! 行内の `code`・`pre`・本文の指定が `monospace` のときの、漢字と欧文の面。

use super::element_language_tests::book_of;
use super::mincho_tests::{faces, settings, system};
use crate::font_order::Os;
use crate::fonts::FontSystem;
use fontdb::{Database, Language, Source, Weight};
use std::sync::Arc;

/// `bytes` の字体を、`family`・`weight` の面として足す。
fn add(db: &mut Database, bytes: &'static [u8], family: &str, weight: u16, monospaced: bool) {
    let mut scratch = Database::new();
    let ids = scratch.load_font_source(Source::Binary(Arc::new(bytes.to_vec())));
    let mut info = scratch.face(ids[0]).expect("字体は読める").clone();
    info.families = vec![(family.to_string(), Language::English_UnitedStates)];
    info.post_script_name = format!("{family}-{weight}");
    info.weight = Weight(weight);
    info.monospaced = monospaced;
    db.push_face_info(info);
}

/// 総称の等幅の家族（`Noto Sans Mono`）が欧文しか持たず、漢字を持つ別の等幅の家族が入っている一覧。
fn latin_only_monospace() -> FontSystem {
    const LATIN: &[u8] = include_bytes!("../../tests/fonts/rtl/HayateTestHebrew.ttf");
    const CJK: &[u8] = include_bytes!("../../tests/fonts/HayateTestSerif.ttf");
    let mut fs = system(Os::Unix, "ja", &["Noto Sans Mono", "Courier New"], &[]);
    let db = fs.db_mut();
    add(db, LATIN, "Noto Sans Mono", 400, true);
    add(db, CJK, "Other Mono", 400, true);
    add(db, CJK, "Noto Sans CJK TC", 400, false);
    add(db, CJK, "Noto Sans CJK KR", 400, false);
    db.set_monospace_family("Noto Sans Mono");
    fs
}

const GOTHICS: [(&str, &str); 4] = [
    ("ja", "Noto Sans CJK JP/400"),
    ("zh-Hans", "Noto Sans CJK SC/400"),
    ("zh-Hant", "Noto Sans CJK TC/400"),
    ("ko", "Noto Sans CJK KR/400"),
];

#[test]
fn kanji_in_inline_code_and_pre_takes_the_gothic_of_the_language() {
    let mut fs = latin_only_monospace();
    for (lang, gothic) in GOTHICS {
        for xhtml in [
            format!("<html><body><p lang='{lang}'><code>本a</code></p></body></html>"),
            format!("<html><body><pre lang='{lang}'>本a</pre></body></html>"),
        ] {
            let found = faces(&mut fs, &book_of(&xhtml), &settings(""));
            assert_eq!(found[&'本'], gothic, "{xhtml}");
            assert_eq!(found[&'a'], "Noto Sans Mono/400", "{xhtml}");
        }
    }
}

#[test]
fn a_monospace_body_takes_the_same_path() {
    let mut fs = latin_only_monospace();
    let book = book_of("<html><body><p>本a</p></body></html>");
    let found = faces(&mut fs, &book, &settings("monospace"));
    assert_eq!(found[&'本'], "Noto Sans CJK JP/400");
    assert_eq!(found[&'a'], "Noto Sans Mono/400");
}

#[test]
fn bold_code_uses_the_monospace_bold_for_latin_and_the_gothic_bold_for_kanji() {
    const CJK: &[u8] = include_bytes!("../../tests/fonts/HayateTestSerif.ttf");
    let mut fs = latin_only_monospace();
    let db = fs.db_mut();
    add(db, CJK, "Noto Sans CJK JP", 700, false);
    add(db, CJK, "Other Mono", 700, true);
    let book = book_of("<html><body><p><code><b>本a</b></code></p></body></html>");
    let found = faces(&mut fs, &book, &settings(""));
    // 総称の家族は細い面だけなので、欧文はほかの等幅の太字。漢字は表の家族の太字。
    assert_eq!(found[&'a'], "Other Mono/700");
    assert_eq!(found[&'本'], "Noto Sans CJK JP/700");
}

#[test]
fn changing_where_monospace_points_changes_the_faces_on_the_same_system() {
    let mut fs = latin_only_monospace();
    let book = book_of("<html><body><pre>a</pre></body></html>");
    let first = faces(&mut fs, &book, &settings(""));
    assert_eq!(first[&'a'], "Noto Sans Mono/400");
    fs.db_mut().set_monospace_family("Other Mono");
    let second = faces(&mut fs, &book, &settings(""));
    assert_eq!(second[&'a'], "Other Mono/400");
}

#[cfg(feature = "svg")]
#[test]
fn svg_text_uses_the_same_families_for_the_five_generics() {
    use resvg::usvg::fontdb::Family as SvgFamily;
    let mut db = Database::new();
    for bytes in [
        &include_bytes!("../../tests/fonts/HayateTestSerif.ttf")[..],
        include_bytes!("../../tests/fonts/HayateTestVariable.ttf"),
        include_bytes!("../../tests/fonts/HayateTestCff.otf"),
        include_bytes!("../../tests/fonts/HayateTestColor.ttf"),
        include_bytes!("../../tests/fonts/rtl/HayateTestHebrew.ttf"),
    ] {
        db.load_font_data(bytes.to_vec());
    }
    let names = [
        "HayateTestVariable",
        "HayateTestCff",
        "HayateTestHebrew",
        "HayateTestColor",
        "HayateTestSerif",
    ];
    db.set_serif_family(names[0]);
    db.set_sans_serif_family(names[1]);
    db.set_monospace_family(names[2]);
    db.set_cursive_family(names[3]);
    db.set_fantasy_family(names[4]);
    let mut fs = crate::fonts::new_font_system("ja".to_string(), db);
    let svg = super::svg::build_svg_font_db(
        &mut fs,
        &[],
        &Default::default(),
        false,
        false,
        None,
        None,
        &Default::default(),
    );
    for (generic, name) in [
        SvgFamily::Serif,
        SvgFamily::SansSerif,
        SvgFamily::Monospace,
        SvgFamily::Cursive,
        SvgFamily::Fantasy,
    ]
    .iter()
    .zip(names)
    {
        assert_eq!(svg.family_name(generic), name);
    }
}
